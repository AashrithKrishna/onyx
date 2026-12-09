//! The editor of one doc tab: a TextKit 1 `NSTextView` over real Letter pages (816x1056 sheets with
//! a gap between, as Google Docs draws them), centred in a canvas under a sticky ruler. The outline
//! floats over the canvas' left margin and comment notes sit right of the page. TextKit 1 is explicit (storage, layout manager, container,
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

use super::store::{self, Extra};
use super::format::{container_of_view, layout_of_view, storage_of_view};
use super::{comments, format, header, outline, toolbar, versions};
use crate::context::AppContext;
use crate::features::window::for_context;

/// The page: 8.5 in wide at 96 dpi, with Google Docs' one-inch margins.
pub const PAGE_WIDTH: f64 = 816.0;
pub const PAGE_HEIGHT: f64 = 1056.0;
/// One inch on every side.
pub const MARGIN: f64 = 96.0;
/// The grey gap between two sheets.
pub const PAGE_GAP: f64 = 12.0;
/// Room for text on one sheet.
pub const TEXT_HEIGHT: f64 = PAGE_HEIGHT - 2.0 * MARGIN;
/// The page as set up in File > Page setup (px at 96 dpi).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geom {
    pub w: f64,
    pub h: f64,
    pub margin: f64,
}

impl Geom {
    /// Room for text across the page.
    pub fn col(&self) -> f64 {
        self.w - 2.0 * self.margin
    }

    /// Room for text down one page.
    pub fn text_h(&self) -> f64 {
        self.h - 2.0 * self.margin
    }

    /// The distance from the top of one page's text to the next's.
    pub fn per_page(&self) -> f64 {
        self.h + PAGE_GAP
    }
}

/// The page size (px) of a paper name ("letter", "a4", "legal").
pub fn paper_size(paper: &str, landscape: bool) -> (f64, f64) {
    let (w, h) = match paper {
        "a4" => (794.0, 1123.0),
        "legal" => (816.0, 1344.0),
        "tabloid" => (1056.0, 1632.0),
        _ => (PAGE_WIDTH, PAGE_HEIGHT),
    };
    if landscape { (h, w) } else { (w, h) }
}

pub fn geom_of(meta: &Extra) -> Geom {
    let (w, h) = paper_size(&meta.paper, meta.landscape);
    Geom { w, h, margin: if meta.margin == 0 { MARGIN } else { f64::from(meta.margin) } }
}
const SAVE_DELAY_MS: u64 = 2000;
pub const OUTLINE_WIDTH: f64 = 220.0;
pub const COMMENTS_WIDTH: f64 = 176.0;
const SIDE: f64 = 16.0;
/// The ruler is 24 tall (the old 18 plus 6).
const RULER_H: f64 = header::RULER_HEIGHT + 6.0;
const CANVAS: u32 = 0xf9fbfd;
/// The `docPanel:` tag of the outline button (outline rows use their index).
pub const OUTLINE_TAG: isize = -1;

pub struct TargetIvars {
    hi: Cell<u64>,
    lo: Cell<u64>,
}

impl TargetIvars {
    fn id(&self) -> Uuid {
        Uuid::from_u64_pair(self.hi.get(), self.lo.get())
    }
}

impl Target {
    /// The tab of the editor this target belongs to.
    pub fn tab_id(&self) -> Uuid {
        self.ivars().id()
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
                if tag == OUTLINE_TAG {
                    e.toggle_outline_overlay();
                } else {
                    outline::click(&e, tag);
                }
            }
        }

        #[unsafe(method(docHeader:))]
        fn doc_header(&self, sender: Option<&AnyObject>) {
            // SAFETY: a button.
            let tag: isize = sender.map_or(0, |s| unsafe { msg_send![s, tag] });
            if let Some(e) = ed(self) {
                header::click(&e, tag);
            }
        }

        #[unsafe(method(docMenu:))]
        fn doc_menu(&self, sender: Option<&NSView>) {
            // SAFETY: a button.
            let tag: isize = sender.map_or(0, |s| unsafe { msg_send![s, tag] });
            if let (Some(e), Some(s)) = (ed(self), sender) {
                header::open_menu(&e, tag.max(0) as usize, s);
            }
        }

        #[unsafe(method(docMenuItem:))]
        fn doc_menu_item(&self, sender: Option<&AnyObject>) {
            // SAFETY: a menu item.
            let tag: isize = sender.map_or(0, |s| unsafe { msg_send![s, tag] });
            if let Some(e) = ed(self) {
                header::menu_item(&e, tag);
            }
        }

        #[unsafe(method(docColor:))]
        fn doc_color(&self, sender: Option<&AnyObject>) {
            if let Some(e) = ed(self) {
                header::gmenus::colour_chosen(&e, sender);
            }
        }

        #[unsafe(method(controlTextDidChange:))]
        fn title_typed(&self, _n: &NSNotification) {
            if let Some(e) = ed(self) {
                e.header.fit_title();
            }
        }

        #[unsafe(method(docTitle:))]
        fn doc_title(&self, _sender: Option<&AnyObject>) {
            if let Some(e) = ed(self) {
                header::title_entered(&e);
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

/// A sheet's colour and its header, footer and page number text.
#[derive(Default)]
pub struct SheetIvars {
    rgb: Cell<u32>,
    text: RefCell<[String; 3]>,
}

fn draw_note(text: &str, x: Option<f64>, y: f64, width: f64) {
    if text.is_empty() {
        return;
    }
    let s = NSString::from_str(text);
    let attrs: Retained<objc2_foundation::NSDictionary<NSString, AnyObject>> = {
        let c: Retained<AnyObject> = Retained::into_super(header::hex(0x5f6368)).into();
        objc2_foundation::NSDictionary::from_retained_objects(&[&*NSString::from_str("NSColor")], &[c])
    };
    // SAFETY: plain string drawing; `size` measures it for right alignment.
    unsafe {
        let w: NSSize = msg_send![&*s, sizeWithAttributes: &*attrs];
        let at = x.unwrap_or(width - 96.0 - w.width);
        let _: () = msg_send![&*s, drawAtPoint: NSPoint::new(at, y), withAttributes: &*attrs];
    }
}

define_class!(
    /// One white page: a 1 px #c7c7c7 border and a faint shadow.
    // SAFETY: NSView may be subclassed; no ivars.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDocSheet"]
    #[ivars = SheetIvars]
    pub struct Sheet;

    impl Sheet {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let b = self.bounds();
            header::hex(0xc7c7c7).setFill();
            objc2_app_kit::NSBezierPath::fillRect(b);
            header::hex(self.ivars().rgb.get()).setFill();
            objc2_app_kit::NSBezierPath::fillRect(NSRect::new(
                NSPoint::new(1.0, 1.0),
                NSSize::new(b.size.width - 2.0, b.size.height - 2.0),
            ));
            let t = self.ivars().text.borrow();
            draw_note(&t[0], Some(96.0), 40.0, b.size.width);
            draw_note(&t[1], Some(96.0), b.size.height - 60.0, b.size.width);
            draw_note(&t[2], None, b.size.height - 60.0, b.size.width);
        }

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
    pub header: header::Header,
    ruler: Retained<header::Ruler>,
    sheets: RefCell<Vec<Retained<Sheet>>>,
    /// The button that opens the outline when the window is too narrow to float it beside the page.
    outline_button: Retained<objc2_app_kit::NSButton>,
    outline_open: Cell<bool>,
    comments_lead: Retained<NSLayoutConstraint>,
    panels: Cell<(bool, bool)>,
    want_outline: Cell<bool>,
    want_comments: Cell<bool>,
    want_ruler: Cell<bool>,
    want_words: Cell<bool>,
    /// View > Show print layout (off: one continuous page) and Mode > Viewing, and the control characters.
    print_layout: Cell<bool>,
    viewing: Cell<bool>,
    /// The page count of the last layout.
    page_count: Cell<usize>,
    /// The title was typed by the user: editing the text no longer changes it.
    title_locked: Cell<bool>,
    pub meta: RefCell<store::Meta>,
    /// Page setup and named versions.
    pub extra: RefCell<Extra>,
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
    format::body_font(format::BODY_SIZE)
}

impl Editor {
    /// Builds the editor of `tab` for doc `doc`, loading its text.
    pub fn build(cx: &Rc<AppContext>, window: u64, tab: Uuid, doc: Uuid) -> Rc<Editor> {
        let mtm = cx.mtm;
        let fill = NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable;
        let container: Retained<NSView> =
            Retained::into_super(header::Fill::new(mtm, 0xf1f3f4, 0.0));
        container.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(900.0, 640.0)));
        header::make_light(&container);
        container.setAutoresizingMask(fill);
        container.setPostsFrameChangedNotifications(true);

        let target = Target::alloc(mtm).set_ivars(TargetIvars { hi: Cell::new(tab.as_u64_pair().0), lo: Cell::new(tab.as_u64_pair().1) });
        // SAFETY: NSObject's designated initialiser.
        let target: Retained<Target> = unsafe { msg_send![super(target), init] };

        // The TextKit 1 stack.
        let storage = NSTextStorage::new();
        let layout = NSLayoutManager::new();
        storage.addLayoutManager(&layout);
        let tc = NSTextContainer::initWithSize(NSTextContainer::alloc(), NSSize::new(PAGE_WIDTH - 2.0 * MARGIN, f64::MAX));
        tc.setWidthTracksTextView(false);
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
        header::gmenus::apply_prefs(cx, &text);
        text.setAutomaticTextReplacementEnabled(true);
        text.setSmartInsertDeleteEnabled(true);
        text.setUsesRuler(false);
        text.setUsesInspectorBar(false);
        text.setVerticallyResizable(false);
        text.setHorizontallyResizable(false);
        text.setTextContainerInset(NSSize::new(MARGIN, MARGIN));
        // The sheets behind it are the paper, so the gaps between pages show the canvas. The page stays
        // white in dark mode too, as in Google Docs: its text is drawn with the light appearance.
        text.setDrawsBackground(false);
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
        let canvas = Canvas::alloc(mtm).set_ivars(());
        // SAFETY: NSView's designated initialiser.
        let canvas: Retained<Canvas> = unsafe { msg_send![super(canvas), initWithFrame: NSRect::new(NSPoint::ZERO, NSSize::new(900.0, 700.0))] };
        canvas.addSubview(&text);

        let scroll = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), NSRect::new(NSPoint::ZERO, NSSize::new(600.0, 600.0)));
        scroll.setHasVerticalScroller(true);
        scroll.setHasHorizontalScroller(true);
        scroll.setAutohidesScrollers(true);
        scroll.setDrawsBackground(true);
                scroll.setDocumentView(Some(&canvas));
        scroll.setPostsFrameChangedNotifications(true);
        scroll.contentView().setPostsBoundsChangedNotifications(true);

        let status = NSTextField::labelWithString(&NSString::from_str(""), mtm);
        status.setFont(Some(&cx.typography.font(Text::Caption, Weight::Regular)));
        status.setTextColor(Some(&header::hex(0x5f6368)));
        status.setAlignment(objc2_app_kit::NSTextAlignment::Right);
        status.setAccessibilityLabel(Some(&NSString::from_str("Word count")));

        let hd = header::Header::build(cx, &target);
        let tb = toolbar::Toolbar::build(cx, &target);
        let ol = outline::Outline::build(cx, &target);
        let cm = comments::Panel::build(cx, &target);
        let ruler = header::Ruler::new(mtm);
        canvas.addSubview(&ruler);
        scroll.setBackgroundColor(&header::hex(CANVAS));

        let outline_button = {
            let img = objc2_app_kit::NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str("list.bullet.indent"),
                Some(&NSString::from_str("Show document outline")),
            );
            // SAFETY: `docHeader:` is on `Target`, which the editor keeps alive.
            let btn = unsafe {
                match &img {
                    Some(i) => objc2_app_kit::NSButton::buttonWithImage_target_action(i, Some(&*target as &AnyObject), Some(sel!(docPanel:)), mtm),
                    None => objc2_app_kit::NSButton::buttonWithTitle_target_action(&NSString::from_str("Outline"), Some(&*target as &AnyObject), Some(sel!(docPanel:)), mtm),
                }
            };
            btn.setBordered(false);
            btn.setTag(OUTLINE_TAG);
            btn.setToolTip(Some(&NSString::from_str("Show document outline")));
            btn.setAccessibilityLabel(Some(&NSString::from_str("Show document outline")));
            btn.setHidden(true);
            btn
        };
        for v in [&*hd.view, &*tb.view as &NSView, &*scroll as &NSView, &*ol.view, &*cm.view, &*outline_button as &NSView, &*status as &NSView] {
            v.setTranslatesAutoresizingMaskIntoConstraints(false);
            container.addSubview(v);
        }
        let c = &container;
        let hv: &NSView = &hd.view;
        hv.topAnchor().constraintEqualToAnchor(&c.topAnchor()).setActive(true);
        hv.leadingAnchor().constraintEqualToAnchor(&c.leadingAnchor()).setActive(true);
        hv.trailingAnchor().constraintEqualToAnchor(&c.trailingAnchor()).setActive(true);
        hv.heightAnchor().constraintEqualToConstant(header::HEIGHT).setActive(true);
        let tbv: &NSView = &tb.view;
        tbv.topAnchor().constraintEqualToAnchor_constant(&hd.view.bottomAnchor(), 6.0).setActive(true);
        tbv.leadingAnchor().constraintEqualToAnchor_constant(&c.leadingAnchor(), 12.0).setActive(true);
        tbv.trailingAnchor().constraintEqualToAnchor_constant(&c.trailingAnchor(), -12.0).setActive(true);
        tbv.heightAnchor().constraintEqualToConstant(toolbar::HEIGHT).setActive(true);
        status.trailingAnchor().constraintEqualToAnchor_constant(&c.trailingAnchor(), -SIDE).setActive(true);
        status.leadingAnchor().constraintGreaterThanOrEqualToAnchor_constant(&c.leadingAnchor(), 14.0).setActive(true);
        status.bottomAnchor().constraintEqualToAnchor_constant(&c.bottomAnchor(), -8.0).setActive(true);
        status.heightAnchor().constraintEqualToConstant(18.0).setActive(true);
        scroll.topAnchor().constraintEqualToAnchor_constant(&tbv.bottomAnchor(), 6.0).setActive(true);
        scroll.bottomAnchor().constraintEqualToAnchor(&c.bottomAnchor()).setActive(true);
        scroll.leadingAnchor().constraintEqualToAnchor(&c.leadingAnchor()).setActive(true);
        scroll.trailingAnchor().constraintEqualToAnchor(&c.trailingAnchor()).setActive(true);
        // The panels float over the canvas: the outline in the left margin, comments right of the page.
        for v in [&*ol.view, &*cm.view] {
            v.topAnchor().constraintEqualToAnchor_constant(&scroll.topAnchor(), RULER_H + 16.0).setActive(true);
            v.bottomAnchor().constraintEqualToAnchor_constant(&scroll.bottomAnchor(), -SIDE).setActive(true);
        }
        ol.view.leadingAnchor().constraintEqualToAnchor_constant(&c.leadingAnchor(), SIDE).setActive(true);
        ol.view.widthAnchor().constraintEqualToConstant(OUTLINE_WIDTH).setActive(true);
        let comments_lead = cm.view.leadingAnchor().constraintEqualToAnchor_constant(&c.leadingAnchor(), 0.0);
        comments_lead.setActive(true);
        cm.view.widthAnchor().constraintEqualToConstant(COMMENTS_WIDTH).setActive(true);
        outline_button.leadingAnchor().constraintEqualToAnchor_constant(&c.leadingAnchor(), 12.0).setActive(true);
        outline_button.topAnchor().constraintEqualToAnchor_constant(&scroll.topAnchor(), RULER_H + 16.0).setActive(true);
        outline_button.widthAnchor().constraintEqualToConstant(32.0).setActive(true);
        outline_button.heightAnchor().constraintEqualToConstant(32.0).setActive(true);
        ol.view.setHidden(false);

        let meta = store::load_meta(cx, doc);
        hd.set_last_edit(meta.edited);
        hd.set_starred(meta.starred);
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
            header: hd,
            ruler,
            sheets: RefCell::new(Vec::new()),
            outline_button,
            outline_open: Cell::new(false),
            comments_lead,
            panels: Cell::new((false, false)),
            want_outline: Cell::new(true),
            want_comments: Cell::new(false),
            want_ruler: Cell::new(true),
            want_words: Cell::new(false),
            print_layout: Cell::new(true),
            viewing: Cell::new(false),
            page_count: Cell::new(1),
            title_locked: Cell::new(false),
            extra: RefCell::new(store::load_extra(cx, doc)),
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
        // A stored title that is not the first line was typed (or imported): keep it.
        let stored = self.meta.borrow().title.clone();
        self.title_locked.set(loaded.is_some() && stored != "Untitled doc" && stored != store::derive_title(&self.text.string().to_string()));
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
        let weak = Rc::downgrade(self);
        let block = block2::RcBlock::new(move |_n: std::ptr::NonNull<NSNotification>| {
            if let Some(e) = weak.upgrade() {
                e.relayout();
            }
        });
        // SAFETY: as above.
        let token = unsafe {
            center.addObserverForName_object_queue_usingBlock(
                Some(&NSString::from_str("NSViewFrameDidChangeNotification")),
                Some(&self.container),
                None,
                &block,
            )
        };
        self.observers.borrow_mut().push(token);
        let weak = Rc::downgrade(self);
        let block = block2::RcBlock::new(move |_n: std::ptr::NonNull<NSNotification>| {
            if let Some(e) = weak.upgrade() {
                e.stick_ruler();
            }
        });
        // SAFETY: as above.
        let token = unsafe {
            center.addObserverForName_object_queue_usingBlock(
                Some(&NSString::from_str("NSViewBoundsDidChangeNotification")),
                Some(&self.scroll.contentView()),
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
        super::export::set_decor(self.decor());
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

    /// Shows the panels the user wants where the page leaves room: the outline floats in the canvas'
    /// left margin and the comments sit right of the page. A narrow window hides the outline behind
    /// a button that opens it over the page. `page_left` is the page's left edge in this view's points.
    fn apply_panels(&self, page_left: f64) {
        let mag = self.scroll.magnification().max(0.1);
        let width = self.container.frame().size.width;
        let page_right = page_left + self.geom().w * mag;
        let clears = page_left >= 2.0 * SIDE + OUTLINE_WIDTH;
        let out = self.want_outline.get() && (clears || self.outline_open.get());
        let com = self.want_comments.get() && width - page_right >= COMMENTS_WIDTH + 2.0 * SIDE;
        self.panels.set((out, com));
        self.outline.view.setHidden(!out);
        self.comments.view.setHidden(!com);
        self.outline_button.setHidden(!self.want_outline.get() || clears);
        // Over the page the outline needs a paper of its own.
        let over = out && !clears;
        self.outline.view.setDrawsBackground(over);
        self.outline.view.setBackgroundColor(&NSColor::whiteColor());
        self.comments_lead.setConstant((page_right + SIDE).max(SIDE));
    }

    /// Opens or closes the outline over the page (a narrow window).
    fn toggle_outline_overlay(&self) {
        self.outline_open.set(!self.outline_open.get());
        self.relayout();
    }

    /// The text container's exclusion bands and the sheets: one band between each two pages, so text
    /// flows over the page break. Returns the page count.
    fn paginate(&self, c: &NSTextContainer, l: &NSLayoutManager) -> usize {
        let g = self.geom();
        let per_page = g.per_page();
        let set = |pages: usize| {
            let bands: Vec<Retained<objc2_app_kit::NSBezierPath>> = (0..pages.saturating_sub(1))
                .map(|n| {
                    let y = n as f64 * per_page + g.text_h();
                    objc2_app_kit::NSBezierPath::bezierPathWithRect(NSRect::new(
                        NSPoint::new(-g.margin, y),
                        NSSize::new(g.col() + 2.0 * g.margin, per_page - g.text_h()),
                    ))
                })
                .collect();
            c.setExclusionPaths(&objc2_foundation::NSArray::from_retained_slice(&bands));
            l.ensureLayoutForTextContainer(c);
            l.usedRectForTextContainer(c).size.height
        };
        if !self.print_layout.get() {
            // Pageless: one long sheet, no bands.
            set(1);
            return 1;
        }
        let needed = |h: f64| if h <= g.text_h() { 1 } else { 1 + ((h - g.text_h()) / per_page).ceil() as usize };
        let mut pages = c.exclusionPaths().count() + 1;
        for _ in 0..4 {
            for _ in 0..12 {
                let n = needed(set(pages));
                if n == pages {
                    break;
                }
                pages = n;
            }
            // A page break line grows or shrinks to end its page; then the pages are counted again.
            if !self.fit_page_breaks(l) {
                break;
            }
        }
        pages
    }

    /// Sizes each page break (a form feed paragraph) so it fills the rest of its page and the next
    /// paragraph starts the next one. True when a break changed.
    fn fit_page_breaks(&self, l: &NSLayoutManager) -> bool {
        let Some(st) = storage_of_view(&self.text) else { return false };
        let text = st.string().to_string();
        if !text.contains('\u{c}') {
            return false;
        }
        let g = self.geom();
        let print = self.print_layout.get();
        let mut changed = false;
        for (i, u) in text.encode_utf16().enumerate().filter(|(_, u)| *u == 12) {
            let gi = l.glyphIndexForCharacterAtIndex(i);
            // SAFETY: no effective range wanted.
            let y = unsafe { l.lineFragmentRectForGlyphAtIndex_effectiveRange(gi, std::ptr::null_mut()) }.origin.y;
            // The form feed and its paragraph end are two lines of the same height.
            let want = if print { (((y / g.per_page()).floor() * g.per_page() + g.text_h() - y) / 2.0).max(1.0) } else { 0.0 };
            let p = format::paragraph_range(&self.text, NSRange::new(i, 0));
            let style = format::mutable_style(format::attr_at(&st, &format::k_para(), i));
            let _ = u;
            if (style.minimumLineHeight() - want).abs() < 0.5 {
                continue;
            }
            style.setMinimumLineHeight(want);
            style.setMaximumLineHeight(want);
            self.suppress_anchor.set(true);
            st.beginEditing();
            // SAFETY: paragraph style over the break's paragraph.
            unsafe {
                let _: () = msg_send![&*st, addAttribute: &*format::k_para(), value: &*style, range: p];
            }
            st.endEditing();
            self.suppress_anchor.set(false);
            changed = true;
        }
        changed
    }

    /// The page as set up (size, orientation, margins).
    pub fn geom(&self) -> Geom {
        geom_of(&self.extra.borrow())
    }

    /// How many pages the doc takes now.
    pub fn pages(&self) -> usize {
        self.page_count.get()
    }

    /// Page setup: paper ("letter", "a4", "legal"), orientation, margin (px) and page colour.
    pub fn set_page(&self, paper: &str, landscape: bool, margin: u32, rgb: Option<u32>) {
        {
            let mut m = self.extra.borrow_mut();
            m.paper = paper.to_owned();
            m.landscape = landscape;
            m.margin = margin;
            m.page_rgb = rgb;
        }
        store::save_extra(&self.cx, self.doc, &self.extra.borrow());
        self.fit_width.set(0.0);
        self.relayout();
    }

    /// Header and footer text and page numbers (drawn on every sheet).
    pub fn set_header_footer(&self, header: &str, footer: &str, numbers: bool) {
        {
            let mut x = self.extra.borrow_mut();
            x.header = header.to_owned();
            x.footer = footer.to_owned();
            x.page_numbers = numbers;
        }
        store::save_extra(&self.cx, self.doc, &self.extra.borrow());
        self.relayout();
    }

    pub fn set_print_layout(&self, on: bool) {
        self.print_layout.set(on);
        self.relayout();
    }

    pub fn print_layout(&self) -> bool {
        self.print_layout.get()
    }

    /// Mode > Viewing: the text can be read and selected but not changed.
    pub fn set_viewing(&self, on: bool) {
        self.viewing.set(on);
        self.text.setEditable(!on);
    }

    pub fn viewing(&self) -> bool {
        self.viewing.get()
    }

    /// Show non-printing characters: spaces, tabs and paragraph ends drawn as marks.
    pub fn set_nonprinting(&self, on: bool) {
        if let Some(l) = layout_of_view(&self.text) {
            // SAFETY: NSLayoutManager's invisible-character switches.
            unsafe {
                let _: () = msg_send![&*l, setShowsInvisibleCharacters: on];
                let _: () = msg_send![&*l, setShowsControlCharacters: on];
            }
            self.text.setNeedsDisplay(true);
        }
    }

    pub fn nonprinting(&self) -> bool {
        layout_of_view(&self.text).is_some_and(|l| {
            // SAFETY: reads the switch.
            unsafe { msg_send![&*l, showsInvisibleCharacters] }
        })
    }

    /// Lays the pages out: a fixed Letter sheet, centred in the canvas, as many as the text needs.
    pub fn relayout(&self) {
        if self.laying_out.replace(true) {
            return;
        }
        let vis = self.scroll.contentView().bounds().size;
        let ruler_h = if self.want_ruler.get() { RULER_H } else { 0.0 };
        let top = ruler_h + SIDE;
        let g = self.geom();
        let pages = match (layout_of_view(&self.text), container_of_view(&self.text)) {
            (Some(l), Some(c)) => {
                // Only when the page setup changed: resizing during an edit upsets the layout manager.
                if (c.containerSize().width - g.col()).abs() > 0.5 {
                    c.setContainerSize(NSSize::new(g.col(), f64::MAX));
                }
                if (self.text.textContainerInset().width - g.margin).abs() > 0.5 {
                    self.text.setTextContainerInset(NSSize::new(g.margin, g.margin));
                }
                if (self.fit_width.get() - g.col()).abs() > 0.5 {
                    self.fit_width.set(g.col());
                    format::fit_images(&self.text, g.col());
                }
                self.paginate(&c, &l)
            }
            _ => 1,
        };
        self.page_count.set(pages);
        // Pageless: the one sheet is as tall as the text needs.
        let sheet_h = match (self.print_layout.get(), layout_of_view(&self.text), container_of_view(&self.text)) {
            (false, Some(l), Some(c)) => (l.usedRectForTextContainer(&c).size.height + 2.0 * g.margin).max(g.h),
            _ => g.h,
        };
        let stack = (pages - 1) as f64 * (g.h + PAGE_GAP) + sheet_h;
        let canvas_w = vis.width.max(g.w + 2.0 * SIDE);
        let x = ((canvas_w - g.w) / 2.0).floor();
        let canvas_h = (top + stack + 2.0 * PAGE_GAP).max(vis.height);
        self.canvas.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(canvas_w, canvas_h)));
        self.text.setFrame(NSRect::new(NSPoint::new(x, top), NSSize::new(g.w, stack)));
        {
            let mut sheets = self.sheets.borrow_mut();
            while sheets.len() < pages {
                let s = Sheet::alloc(self.cx.mtm).set_ivars(SheetIvars::default());
                // SAFETY: NSView's designated initialiser.
                let s: Retained<Sheet> = unsafe { msg_send![super(s), initWithFrame: NSRect::ZERO] };
                s.setWantsLayer(true);
                if let Some(layer) = s.layer() {
                    // SAFETY: CALayer shadow properties.
                    unsafe {
                        let _: () = msg_send![&*layer, setShadowOpacity: 0.12f32];
                        let _: () = msg_send![&*layer, setShadowRadius: 2.0f64];
                        let _: () = msg_send![&*layer, setShadowOffset: NSSize::new(0.0, -1.0)];
                        let _: () = msg_send![&*layer, setMasksToBounds: false];
                    }
                }
                s.setAccessibilityElement(false);
                self.canvas.addSubview_positioned_relativeTo(&s, objc2_app_kit::NSWindowOrderingMode::Below, Some(&self.text));
                sheets.push(s);
            }
            for s in sheets.drain(pages..) {
                s.removeFromSuperview();
            }
            let rgb = self.extra.borrow().page_rgb.unwrap_or(0xffffff);
            for (n, s) in sheets.iter().enumerate() {
                let h = if n + 1 == pages { sheet_h } else { g.h };
                s.ivars().rgb.set(rgb);
                {
                    let x = self.extra.borrow();
                    *s.ivars().text.borrow_mut() = [x.header.clone(), x.footer.clone(), if x.page_numbers { (n + 1).to_string() } else { String::new() }];
                }
                s.setNeedsDisplay(true);
                s.setFrame(NSRect::new(NSPoint::new(x, top + n as f64 * (g.h + PAGE_GAP)), NSSize::new(g.w, h)));
            }
        }
        self.ruler.setHidden(ruler_h == 0.0);
        self.ruler.ivars().set(g.margin);
        self.ruler.setNeedsDisplay(true);
        self.ruler.setFrame(NSRect::new(NSPoint::new(x, 0.0), NSSize::new(g.w, RULER_H)));
        self.stick_ruler();
        let mag = self.scroll.magnification().max(0.1);
        let bx = self.scroll.contentView().bounds().origin.x;
        self.apply_panels((x - bx) * mag);
        self.laying_out.set(false);
    }

    /// The ruler stays at the top of what shows, as Google's does.
    pub fn stick_ruler(&self) {
        let mut f = self.ruler.frame();
        let y = self.scroll.contentView().bounds().origin.y.max(0.0);
        if (f.origin.y - y).abs() > 0.1 {
            f.origin.y = y;
            self.ruler.setFrame(f);
        }
    }

    /// Whether the outline is open over the page (a narrow window) rather than beside it.
    pub fn outline_overlaid(&self) -> bool {
        self.panels.get().0 && !self.outline_button.isHidden()
    }

    /// The sheets' frames in the canvas (for the self-test).
    pub fn sheet_frames(&self) -> Vec<NSRect> {
        self.sheets.borrow().iter().map(|s| s.frame()).collect()
    }

    /// How many line fragments lie inside a page break's excluded band (should be none).
    pub fn lines_in_bands(&self) -> usize {
        let (Some(l), Some(c)) = (layout_of_view(&self.text), container_of_view(&self.text)) else { return 0 };
        let g = self.geom();
        let per_page = g.per_page();
        let bands = c.exclusionPaths().count();
        let (mut at, mut bad) = (0, 0);
        let total = l.numberOfGlyphs();
        while at < total {
            let mut range = NSRange::new(0, 0);
            // SAFETY: `range` is a valid out pointer.
            let r = unsafe { l.lineFragmentRectForGlyphAtIndex_effectiveRange_withoutAdditionalLayout(at, &mut range as *mut NSRange, false) };
            for n in 0..bands {
                let (lo, hi) = (n as f64 * per_page + g.text_h(), (n + 1) as f64 * per_page);
                if r.origin.y + r.size.height > lo + 0.5 && r.origin.y < hi - 0.5 {
                    bad += 1;
                }
            }
            at = range.location + range.length.max(1);
        }
        bad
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
        let (words, _, _) = header::counts(&self.text.string().to_string());
        let line = format!("{words} {}", if words == 1 { "word" } else { "words" });
        self.status.setStringValue(&NSString::from_str(&line));
        self.status.setHidden(!self.want_words.get());
    }

    /// The tab's title follows the first line of the doc (until the user types a title).
    fn sync_title(&self, force: bool) {
        let title = if self.title_locked.get() { self.meta.borrow().title.clone() } else { store::derive_title(&self.text.string().to_string()) };
        self.header.show_title(&title);
        if !force && *self.last_title.borrow() == title {
            return;
        }
        *self.last_title.borrow_mut() = title.clone();
        self.meta.borrow_mut().title = title.clone();
        // The sidebar's Onyx Docs rows read saved titles: keep them in step as the name changes.
        if !force {
            store::save_meta(&self.cx, self.doc, &self.meta.borrow());
            super::sidebar::refresh_all();
        }
        super::set_tab_title(&self.cx, self.tab, &title);
        if let Some(b) = for_context(&self.cx) {
            b.window.setTitle(&NSString::from_str(&title));
        }
    }

    /// The user typed a new title in the header: the doc and its tab take that name.
    pub fn rename(&self, name: &str) {
        let name = name.trim();
        self.title_locked.set(!name.is_empty());
        if name.is_empty() {
            self.meta.borrow_mut().title.clear();
        } else {
            self.meta.borrow_mut().title = name.chars().take(120).collect();
        }
        self.sync_title(true);
        self.dirty.set(true);
        self.save_now();
    }

    /// The ruler's frame (for the self-test).
    pub fn ruler_frame(&self) -> NSRect {
        self.ruler.frame()
    }

    /// The word count label (for the self-test).
    pub fn status_view(&self) -> Retained<NSTextField> {
        self.status.clone()
    }

    /// The Share pill, where the share picker anchors.
    pub fn share_anchor(&self) -> Retained<NSView> {
        self.header.share.clone()
    }

    /// The text changed by typing or a command.
    pub fn edited(self: &Rc<Self>) {
        self.dirty.set(true);
        self.header.set_saved("Saving\u{2026}");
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
            self.header.set_saved("Couldn't save");
            self.dirty.set(true);
            return;
        }
        let renamed = store::load_meta(&self.cx, self.doc).title != self.meta.borrow().title;
        store::save_meta(&self.cx, self.doc, &self.meta.borrow());
        self.header.set_saved("Saved to this Mac");
        let title = self.meta.borrow().title.clone();
        if renamed {
            // The sidebar's Onyx Docs rows read saved titles.
            super::sidebar::refresh_all();
        }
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
        self.want_outline.set(on);
        self.relayout();
    }

    /// Whether the outline is switched on (it still folds away in a narrow window).
    pub fn outline_shown(&self) -> bool {
        self.want_outline.get()
    }

    pub fn show_comments(&self, on: bool) {
        self.want_comments.set(on);
        self.relayout();
    }

    pub fn comments_shown(&self) -> bool {
        self.want_comments.get()
    }

    pub fn show_ruler(&self, on: bool) {
        self.want_ruler.set(on);
        self.relayout();
    }

    pub fn ruler_shown(&self) -> bool {
        self.want_ruler.get()
    }

    pub fn show_words(&self, on: bool) {
        self.want_words.set(on);
        self.status.setHidden(!on);
    }

    pub fn words_shown(&self) -> bool {
        self.want_words.get()
    }

    /// Whether the panels are on screen now (they fold away when the window is narrow).
    pub fn panels_visible(&self) -> (bool, bool) {
        self.panels.get()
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

    /// The page setup as the exporters and the printer use it.
    pub fn decor(&self) -> super::export::Decor {
        let x = self.extra.borrow();
        let g = geom_of(&x);
        super::export::Decor {
            header: x.header.clone(),
            footer: x.footer.clone(),
            numbers: x.page_numbers,
            paper_pt: Some((g.w * 0.75, g.h * 0.75)),
            margin_pt: Some(g.margin * 0.75),
        }
    }

    /// Prints the doc: the print panel (with its preview) as a sheet on its window, with the
    /// header, footer and page numbers.
    pub fn print(&self) {
        let attr = self.export_copy();
        super::export::print_doc(&attr, self.text.window().as_deref());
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
