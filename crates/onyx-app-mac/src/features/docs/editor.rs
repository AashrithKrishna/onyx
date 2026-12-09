//! The editor of one doc tab: a TextKit 1 `NSTextView` on a white page that is centred in a grey
//! canvas (as Google Docs does), with the toolbar above, the outline on the left, comment notes on
//! the right and a word count below. TextKit 1 is explicit (storage, layout manager, container,
//! view) because tables need `NSTextTable`, which TextKit 2 does not draw.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use objc2::rc::Retained;
use objc2_app_kit::NSAccessibility as _;
use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAutoresizingMaskOptions, NSColor, NSFont, NSLayoutConstraint, NSLayoutManager, NSMenuItem, NSScrollView,
    NSTextContainer, NSTextField, NSTextStorage, NSTextView, NSView,
};
use objc2_foundation::{
    NSAttributedString, NSNotification, NSNotificationCenter, NSPoint, NSRange, NSRect, NSSize, NSString,
};
use onyx_core::fonts::{Text, Weight};
use uuid::Uuid;

use super::store::{self, Meta};
use super::format::{container_of_view, layout_of_view, storage_of_view};
use super::{comments, format, outline, toolbar, versions};
use crate::context::AppContext;

/// The page: 8.5 in wide at 96 dpi, with Google Docs' one-inch margins.
pub const PAGE_WIDTH: f64 = 816.0;
const MARGIN_X: f64 = 72.0;
const MARGIN_Y: f64 = 64.0;
const GUTTER: f64 = 28.0;
const SAVE_DELAY_MS: u64 = 2000;
const OUTLINE_WIDTH: f64 = 220.0;
const COMMENTS_WIDTH: f64 = 280.0;

pub struct TargetIvars {
    hi: Cell<u64>,
    lo: Cell<u64>,
}

impl TargetIvars {
    fn id(&self) -> Uuid {
        Uuid::from_u64_pair(self.hi.get(), self.lo.get())
    }
}

fn ed(t: &Target) -> Option<Rc<Editor>> {
    super::editor_of(t.ivars().id())
}

define_class!(
    /// Target of the toolbar's controls and delegate of the text view and its storage.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDocTarget"]
    #[ivars = TargetIvars]
    pub struct Target;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(docAct:))]
        fn doc_act(&self, sender: Option<&AnyObject>) {
            // SAFETY: every sender is an NSControl or NSMenuItem, both with `tag`.
            let tag: isize = sender.map_or(0, |s| unsafe { msg_send![s, tag] });
            if let Some(e) = ed(self) {
                toolbar::act(&e, tag);
            }
        }

        #[unsafe(method(docPopup:))]
        fn doc_popup(&self, sender: Option<&AnyObject>) {
            let Some(s) = sender else { return };
            // SAFETY: sender is an NSPopUpButton or NSMenuItem.
            let (tag, index, title): (isize, isize, Retained<NSString>) = unsafe {
                let tag: isize = msg_send![s, tag];
                let index: isize = msg_send![s, indexOfSelectedItem];
                let title: Retained<NSString> = msg_send![s, titleOfSelectedItem];
                (tag, index, title)
            };
            if let Some(e) = ed(self) {
                toolbar::popup(&e, tag, index.max(0) as usize, &title.to_string());
            }
        }

        #[unsafe(method(docSize:))]
        fn doc_size(&self, sender: Option<&NSTextField>) {
            if let (Some(e), Some(s)) = (ed(self), sender) {
                toolbar::size_typed(&e, &s.stringValue().to_string());
            }
        }

        #[unsafe(method(docPanel:))]
        fn doc_panel(&self, sender: Option<&AnyObject>) {
            // SAFETY: a button.
            let tag: isize = sender.map_or(0, |s| unsafe { msg_send![s, tag] });
            if let Some(e) = ed(self) {
                outline::click(&e, tag);
            }
        }

        #[unsafe(method(docComment:))]
        fn doc_comment(&self, sender: Option<&AnyObject>) {
            // SAFETY: a button.
            let tag: isize = sender.map_or(0, |s| unsafe { msg_send![s, tag] });
            if let Some(e) = ed(self) {
                comments::click(&e, tag);
            }
        }

        // MARK: NSTextViewDelegate

        #[unsafe(method(textView:shouldChangeTextInRange:replacementString:))]
        fn should_change(&self, _tv: &NSTextView, range: NSRange, replacement: Option<&NSString>) -> Bool {
            let Some(e) = ed(self) else { return Bool::YES };
            let r = replacement.map(|s| s.to_string());
            Bool::new(!format::before_typing(&e, range, r.as_deref()))
        }

        #[unsafe(method(textView:doCommandBySelector:))]
        fn do_command(&self, _tv: &NSTextView, command: Sel) -> Bool {
            let Some(e) = ed(self) else { return Bool::NO };
            Bool::new(format::command(&e, command))
        }

        #[unsafe(method(textViewDidChangeSelection:))]
        fn selection_changed(&self, _n: &NSNotification) {
            if let Some(e) = ed(self) {
                toolbar::sync(&e);
            }
        }

        #[unsafe(method(textDidChange:))]
        fn text_changed(&self, _n: &NSNotification) {
            if let Some(e) = ed(self) {
                e.edited();
            }
        }

        #[unsafe(method(textDidEndEditing:))]
        fn ended(&self, _n: &NSNotification) {
            if let Some(e) = ed(self) {
                e.save_now();
            }
        }

        #[unsafe(method(textView:clickedOnLink:atIndex:))]
        fn clicked_link(&self, _tv: &NSTextView, link: &AnyObject, _at: usize) -> Bool {
            let Some(e) = ed(self) else { return Bool::NO };
            Bool::new(format::open_link(&e, link))
        }

        #[unsafe(method(textView:clickedOnCell:inRect:atIndex:))]
        fn clicked_cell(&self, _tv: &NSTextView, _cell: &AnyObject, _rect: NSRect, at: usize) {
            if let Some(e) = ed(self) {
                format::toggle_check_at(&e, at);
            }
        }

        // MARK: NSTextStorageDelegate

        #[unsafe(method(textStorage:didProcessEditing:range:changeInLength:))]
        fn processed(&self, _s: &NSTextStorage, actions: usize, range: NSRange, delta: isize) {
            // Bit 0 is "edited characters" (bit 1 is attributes only).
            if actions & 2 != 0
                && let Some(e) = ed(self)
            {
                e.anchor_shift(range, delta);
            }
        }
    }
);

define_class!(
    /// The view the doc's page and chrome sit in: flipped so the page starts at the top.
    // SAFETY: NSView may be subclassed; no ivars, no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDocCanvas"]
    pub struct Canvas;

    impl Canvas {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

pub struct Editor {
    pub tab: Uuid,
    pub doc: Uuid,
    pub window: u64,
    pub cx: Rc<AppContext>,
    /// What the host shows.
    pub container: Retained<NSView>,
    pub text: Retained<NSTextView>,
    pub scroll: Retained<NSScrollView>,
    canvas: Retained<Canvas>,
    pub target: Retained<Target>,
    pub toolbar: toolbar::Toolbar,
    pub outline: outline::Outline,
    pub comments: comments::Panel,
    status: Retained<NSTextField>,
    outline_width: Retained<NSLayoutConstraint>,
    comments_width: Retained<NSLayoutConstraint>,
    pub meta: RefCell<Meta>,
    dirty: Cell<bool>,
    generation: Cell<u64>,
    laying_out: Cell<bool>,
    /// The column width the pictures were last sized for (0 forces a refit).
    pub fit_width: Cell<f64>,
    last_title: RefCell<String>,
    snapshot_at: Cell<i64>,
    observers: RefCell<Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>>,
    pub(super) suppress_anchor: Cell<bool>,
}

fn page_font() -> Retained<NSFont> {
    NSFont::systemFontOfSize(format::BODY_SIZE)
}

fn pin(v: &NSView, to: &NSView, top: bool, bottom: bool) {
    let _ = (v, to, top, bottom);
}

impl Editor {
    /// Builds the editor of `tab` for doc `doc`, loading its text.
    pub fn build(cx: &Rc<AppContext>, window: u64, tab: Uuid, doc: Uuid) -> Rc<Editor> {
        let mtm = cx.mtm;
        let _ = pin;
        let fill = NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable;
        let container = NSView::initWithFrame(NSView::alloc(mtm), NSRect::new(NSPoint::ZERO, NSSize::new(900.0, 640.0)));
        container.setAutoresizingMask(fill);

        let target = Target::alloc(mtm).set_ivars(TargetIvars { hi: Cell::new(tab.as_u64_pair().0), lo: Cell::new(tab.as_u64_pair().1) });
        // SAFETY: NSObject's designated initialiser.
        let target: Retained<Target> = unsafe { msg_send![super(target), init] };

        // The TextKit 1 stack.
        let storage = NSTextStorage::new();
        let layout = NSLayoutManager::new();
        storage.addLayoutManager(&layout);
        let tc = NSTextContainer::initWithSize(NSTextContainer::alloc(), NSSize::new(PAGE_WIDTH - 2.0 * MARGIN_X, f64::MAX));
        tc.setWidthTracksTextView(true);
        layout.addTextContainer(&tc);
        let text = NSTextView::initWithFrame_textContainer(
            NSTextView::alloc(mtm),
            NSRect::new(NSPoint::ZERO, NSSize::new(PAGE_WIDTH, 900.0)),
            Some(&tc),
        );
        text.setRichText(true);
        text.setImportsGraphics(true);
        text.setAllowsUndo(true);
        text.setAllowsImageEditing(false); // true shows the Markup pill on every picture and checkbox
        text.setUsesFindBar(true);
        text.setIncrementalSearchingEnabled(true);
        text.setContinuousSpellCheckingEnabled(true);
        text.setGrammarCheckingEnabled(true);
        text.setAutomaticSpellingCorrectionEnabled(true);
        text.setAutomaticQuoteSubstitutionEnabled(true);
        text.setAutomaticDashSubstitutionEnabled(true);
        text.setAutomaticLinkDetectionEnabled(true);
        text.setAutomaticTextReplacementEnabled(true);
        text.setSmartInsertDeleteEnabled(true);
        text.setUsesRuler(false);
        text.setUsesInspectorBar(false);
        text.setVerticallyResizable(false);
        text.setHorizontallyResizable(false);
        text.setTextContainerInset(NSSize::new(MARGIN_X, MARGIN_Y));
        text.setDrawsBackground(true);
        // The page stays paper-white in dark mode too, as in Google Docs: its text is drawn
        // with the light appearance so saved colours mean the same in both.
        text.setBackgroundColor(&NSColor::whiteColor());
        text.setInsertionPointColor(Some(&NSColor::blackColor()));
        // SAFETY: NSAppearance lookup by name.
        unsafe {
            let aqua: Option<Retained<AnyObject>> =
                msg_send![objc2::class!(NSAppearance), appearanceNamed: &*NSString::from_str("NSAppearanceNameAqua")];
            let _: () = msg_send![&*text, setAppearance: aqua.as_deref()];
        }
        text.setFont(Some(&page_font()));
        text.setWantsLayer(true);
        text.setAccessibilityLabel(Some(&NSString::from_str("Document text")));
        // SAFETY: delegates are plain unretained references; the editor keeps `target` alive.
        unsafe {
            let _: () = msg_send![&*text, setDelegate: &*target];
            let _: () = msg_send![&*storage, setDelegate: &*target];
        }
        if let Some(layer) = text.layer() {
            // SAFETY: CALayer shadow properties.
            unsafe {
                let _: () = msg_send![&*layer, setShadowOpacity: 0.28f32];
                let _: () = msg_send![&*layer, setShadowRadius: 5.0f64];
                let _: () = msg_send![&*layer, setShadowOffset: NSSize::new(0.0, -1.5)];
                let _: () = msg_send![&*layer, setMasksToBounds: false];
            }
        }

        let canvas = Canvas::alloc(mtm).set_ivars(());
        // SAFETY: NSView's designated initialiser.
        let canvas: Retained<Canvas> = unsafe { msg_send![super(canvas), initWithFrame: NSRect::new(NSPoint::ZERO, NSSize::new(900.0, 700.0))] };
        canvas.addSubview(&text);

        let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), NSRect::new(NSPoint::ZERO, NSSize::new(600.0, 600.0)));
        scroll.setHasVerticalScroller(true);
        scroll.setHasHorizontalScroller(false);
        scroll.setAutohidesScrollers(true);
        scroll.setDrawsBackground(true);
        scroll.setBackgroundColor(&NSColor::underPageBackgroundColor());
        scroll.setDocumentView(Some(&canvas));
        scroll.setPostsFrameChangedNotifications(true);

        let status = NSTextField::labelWithString(&NSString::from_str(""), mtm);
        status.setFont(Some(&cx.typography.font(Text::Caption, Weight::Regular)));
        status.setTextColor(Some(&NSColor::secondaryLabelColor()));
        status.setAccessibilityLabel(Some(&NSString::from_str("Word count")));

        let tb = toolbar::Toolbar::build(cx, &target);
        let ol = outline::Outline::build(cx, &target);
        let cm = comments::Panel::build(cx, &target);

        for v in [&*tb.view, &*ol.view, &*cm.view, &*scroll as &NSView, &*status as &NSView] {
            v.setTranslatesAutoresizingMaskIntoConstraints(false);
            container.addSubview(v);
        }
        let sep = |a: &NSView, b: &NSView| a.topAnchor().constraintEqualToAnchor(&b.bottomAnchor()).setActive(true);
        let c = &container;
        tb.view.topAnchor().constraintEqualToAnchor(&c.topAnchor()).setActive(true);
        tb.view.leadingAnchor().constraintEqualToAnchor(&c.leadingAnchor()).setActive(true);
        tb.view.trailingAnchor().constraintEqualToAnchor(&c.trailingAnchor()).setActive(true);
        tb.view.heightAnchor().constraintEqualToConstant(toolbar::HEIGHT).setActive(true);
        status.leadingAnchor().constraintEqualToAnchor_constant(&c.leadingAnchor(), 14.0).setActive(true);
        status.trailingAnchor().constraintLessThanOrEqualToAnchor_constant(&c.trailingAnchor(), -14.0).setActive(true);
        status.bottomAnchor().constraintEqualToAnchor_constant(&c.bottomAnchor(), -4.0).setActive(true);
        status.heightAnchor().constraintEqualToConstant(18.0).setActive(true);
        for v in [&*ol.view, &*scroll as &NSView, &*cm.view] {
            sep(v, &tb.view);
            v.bottomAnchor().constraintEqualToAnchor(&status.topAnchor()).setActive(true);
        }
        ol.view.leadingAnchor().constraintEqualToAnchor(&c.leadingAnchor()).setActive(true);
        let outline_width = ol.view.widthAnchor().constraintEqualToConstant(0.0);
        outline_width.setActive(true);
        scroll.leadingAnchor().constraintEqualToAnchor(&ol.view.trailingAnchor()).setActive(true);
        scroll.trailingAnchor().constraintEqualToAnchor(&cm.view.leadingAnchor()).setActive(true);
        cm.view.trailingAnchor().constraintEqualToAnchor(&c.trailingAnchor()).setActive(true);
        let comments_width = cm.view.widthAnchor().constraintEqualToConstant(0.0);
        comments_width.setActive(true);

        let meta = store::load_meta(cx, doc);
        let ed = Rc::new(Editor {
            tab,
            doc,
            window,
            cx: cx.clone(),
            container,
            text,
            scroll,
            canvas,
            target,
            toolbar: tb,
            outline: ol,
            comments: cm,
            status,
            outline_width,
            comments_width,
            meta: RefCell::new(meta),
            dirty: Cell::new(false),
            generation: Cell::new(0),
            laying_out: Cell::new(false),
            fit_width: Cell::new(0.0),
            last_title: RefCell::new(String::new()),
            snapshot_at: Cell::new(store::now_ms()),
            observers: RefCell::new(Vec::new()),
            suppress_anchor: Cell::new(false),
        });
        ed.load();
        ed.observe();
        ed
    }

    fn load(&self) {
        let loaded = store::read_text(&self.cx, self.doc);
        if let Some(t) = &loaded
            && let Some(storage) = storage_of_view(&self.text)
        {
            self.suppress_anchor.set(true);
            storage.setAttributedString(t);
            self.suppress_anchor.set(false);
        } else {
            self.text.setFont(Some(&page_font()));
        }
        format::set_defaults(&self.text);
        // Clear the undo stack the load made.
        if let Some(u) = self.text.undoManager() {
            u.removeAllActions();
        }
        if loaded.is_some() {
            versions::snapshot_on_open(&self.cx, self.doc);
        }
        self.after_change();
        self.sync_title(true);
    }

    fn observe(self: &Rc<Self>) {
        let center = NSNotificationCenter::defaultCenter();
        let weak = Rc::downgrade(self);
        let block = block2::RcBlock::new(move |_n: std::ptr::NonNull<NSNotification>| {
            if let Some(e) = weak.upgrade() {
                e.relayout();
            }
        });
        // SAFETY: the observer is removed in `teardown`; the block holds a weak reference.
        let token = unsafe {
            center.addObserverForName_object_queue_usingBlock(
                Some(&NSString::from_str("NSViewFrameDidChangeNotification")),
                Some(&self.scroll),
                None,
                &block,
            )
        };
        self.observers.borrow_mut().push(token);
    }

    /// A copy of the text (what import, export and share read).
    pub fn text_copy(&self) -> Retained<NSAttributedString> {
        match storage_of_view(&self.text) {
            Some(s) => NSAttributedString::initWithAttributedString(NSAttributedString::alloc(), &s),
            None => NSAttributedString::new(),
        }
    }

    /// `text_copy` for export and sharing: headings and checklist items marked for the exporters.
    pub fn export_copy(&self) -> Retained<NSAttributedString> {
        format::export_copy(&self.text_copy())
    }

    pub fn replace_all(&self, text: &NSAttributedString) {
        if let Some(s) = storage_of_view(&self.text) {
            self.suppress_anchor.set(true);
            s.setAttributedString(text);
            self.suppress_anchor.set(false);
        }
        self.meta.borrow_mut().comments.clear();
        format::set_defaults(&self.text);
        self.after_change();
        self.sync_title(false);
    }

    /// Lays the page out: centred, as wide as fits, as tall as the text.
    pub fn relayout(&self) {
        if self.laying_out.replace(true) {
            return;
        }
        let vis = self.scroll.contentSize();
        let width = (vis.width - 2.0 * GUTTER).clamp(280.0, PAGE_WIDTH);
        let inset_x = if width < PAGE_WIDTH { (MARGIN_X * width / PAGE_WIDTH).max(24.0) } else { MARGIN_X };
        self.text.setTextContainerInset(NSSize::new(inset_x, MARGIN_Y));
        let min_h = (vis.height - 2.0 * GUTTER).max(560.0);
        let used = match (layout_of_view(&self.text), container_of_view(&self.text)) {
            (Some(l), Some(c)) => {
                // The container is as wide as the page minus its margins.
                let column = width - 2.0 * inset_x;
                c.setContainerSize(NSSize::new(column, f64::MAX));
                if (self.fit_width.get() - column).abs() > 0.5 {
                    self.fit_width.set(column);
                    format::fit_images(&self.text, column);
                }
                l.ensureLayoutForTextContainer(&c);
                l.usedRectForTextContainer(&c).size.height
            }
            _ => 0.0,
        };
        let height = (used + 2.0 * MARGIN_Y).max(min_h);
        let canvas_w = vis.width.max(width + 2.0 * GUTTER);
        self.canvas.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(canvas_w, height + 2.0 * GUTTER)));
        self.text.setFrame(NSRect::new(NSPoint::new(((canvas_w - width) / 2.0).floor(), GUTTER), NSSize::new(width, height)));
        self.laying_out.set(false);
    }

    /// Everything that depends on the text: the page's height, the word count, the title, the
    /// outline and the comment highlights.
    fn after_change(&self) {
        self.relayout();
        self.update_status();
        self.outline.refresh(self);
        comments::refresh(self);
        toolbar::sync(self);
    }

    fn update_status(&self) {
        let s = self.text.string().to_string();
        let words = s.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).count();
        let chars = s.chars().filter(|c| *c != '\u{fffc}').count();
        let line = format!("{words} {} · {chars} characters", if words == 1 { "word" } else { "words" });
        self.status.setStringValue(&NSString::from_str(&line));
    }

    /// The tab's title follows the first line of the doc.
    fn sync_title(&self, force: bool) {
        let title = store::derive_title(&self.text.string().to_string());
        if !force && *self.last_title.borrow() == title {
            return;
        }
        *self.last_title.borrow_mut() = title.clone();
        self.meta.borrow_mut().title = title.clone();
        super::set_tab_title(&self.cx, self.tab, &title);
    }

    /// The text changed by typing or a command.
    pub fn edited(self: &Rc<Self>) {
        self.dirty.set(true);
        self.after_change();
        self.sync_title(false);
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        let tab = self.tab;
        crate::later(SAVE_DELAY_MS, move || {
            if let Some(e) = super::editor_of(tab)
                && e.generation.get() == generation
            {
                e.save_now();
            }
        });
    }

    /// Writes the doc now (when it changed).
    pub fn save_now(&self) {
        if !self.dirty.replace(false) {
            return;
        }
        let Some(storage) = storage_of_view(&self.text) else { return };
        let now = store::now_ms();
        {
            let mut m = self.meta.borrow_mut();
            m.edited = now;
            if m.created == 0 {
                m.created = now;
            }
            if m.space.is_empty() {
                m.space = self.cx.controller.borrow().current_space().to_string();
            }
        }
        let _ = std::fs::create_dir_all(store::docs_dir(&self.cx));
        if let Err(e) = store::write_rtfd(&storage, &store::rtfd_path(&self.cx, self.doc)) {
            eprintln!("onyx: couldn't save a doc: {e}");
            self.dirty.set(true);
            return;
        }
        store::save_meta(&self.cx, self.doc, &self.meta.borrow());
        let title = self.meta.borrow().title.clone();
        super::search::index(&self.doc.to_string(), &title, &storage.string().to_string());
        if now - self.snapshot_at.get() >= versions::INTERVAL_MS {
            self.snapshot_at.set(now);
            versions::snapshot(&self.cx, self.doc);
        }
    }

    /// Comment anchors follow an edit of `range` that changed the length by `delta`.
    fn anchor_shift(&self, range: NSRange, delta: isize) {
        if self.suppress_anchor.get() {
            return;
        }
        let new_len = range.length;
        let old_len = (new_len as isize - delta).max(0) as usize;
        let mut m = self.meta.borrow_mut();
        let before = m.comments.len();
        m.comments.retain_mut(|c| match store::shift_range(c.start, c.len, range.location, old_len, new_len) {
            Some((s, l)) => {
                c.start = s;
                c.len = l;
                true
            }
            None => false,
        });
        let _ = before;
    }

    pub fn show_outline(&self, on: bool) {
        self.outline_width.setConstant(if on { OUTLINE_WIDTH } else { 0.0 });
        self.outline.view.setHidden(!on);
        self.relayout();
    }

    pub fn outline_shown(&self) -> bool {
        self.outline_width.constant() > 0.0
    }

    pub fn show_comments(&self, on: bool) {
        self.comments_width.setConstant(if on { COMMENTS_WIDTH } else { 0.0 });
        self.comments.view.setHidden(!on);
        self.relayout();
    }

    pub fn comments_shown(&self) -> bool {
        self.comments_width.constant() > 0.0
    }

    /// Finder actions: 1 show the find bar, 2 next, 3 previous, 12 show replace.
    pub fn finder(&self, action: isize) {
        let item = NSMenuItem::new(self.cx.mtm);
        item.setTag(action);
        // SAFETY: NSTextView's finder action reads only the sender's tag.
        unsafe {
            let _: () = msg_send![&*self.text, performTextFinderAction: &*item];
        }
    }

    /// Prints the doc (the print panel as a sheet on its window).
    pub fn print(&self) {
        // SAFETY: NSTextView prints itself; the operation shows its own panel.
        unsafe {
            let _: () = msg_send![&*self.text, print: std::ptr::null::<AnyObject>()];
        }
    }

    pub fn focus(&self) {
        if let Some(w) = self.text.window() {
            w.makeFirstResponder(Some(&self.text));
        }
    }

    /// Releases what the editor holds in the app (observers); the views go with the `Rc`.
    pub fn teardown(&self) {
        self.save_now();
        let center = NSNotificationCenter::defaultCenter();
        for o in self.observers.borrow_mut().drain(..) {
            // SAFETY: removing the observers `observe` added.
            unsafe { center.removeObserver(o.as_ref()) };
        }
        // SAFETY: the delegates point at `target`, which dies with the editor.
        unsafe {
            let _: () = msg_send![&*self.text, setDelegate: std::ptr::null::<AnyObject>()];
            if let Some(s) = storage_of_view(&self.text) {
                let _: () = msg_send![&*s, setDelegate: std::ptr::null::<AnyObject>()];
            }
        }
        self.container.removeFromSuperview();
    }
}

#[allow(dead_code, reason = "keeps MainThreadMarker imported for the build helpers")]
fn _mtm(_: MainThreadMarker) {}

#[allow(dead_code, reason = "documents the selector used by `format::command`")]
fn _sel() -> Sel {
    sel!(insertNewline:)
}
