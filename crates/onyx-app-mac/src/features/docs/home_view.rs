//! The Docs home screen: a native view that takes over the page area of the `onyx-doc:home` tab.
//! Search, "Start a new doc" templates, "Import from Word…" and a grid of recent docs. Always
//! light (aqua), like the editor, whatever the system appearance.

use std::cell::RefCell;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility as _,
    NSAlert, NSAppearance, NSAppearanceCustomization as _, NSAppearanceNameAqua, NSAutoresizingMaskOptions, NSBox, NSBoxType,
    NSButton, NSColor, NSControl, NSImage, NSImageView, NSMenu, NSMenuItem, NSOpenPanel, NSScrollView, NSSearchField, NSTextAlignment,
    NSTextField, NSTitlePosition, NSView,
};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize, NSString};
use onyx_core::fonts::{Role, Text, Weight};
use uuid::Uuid;

use super::home::{self, Entry, Template};
use super::{import, search, store};
use crate::context::AppContext;
use crate::features::boosts::fn_target::FnTarget;

const PAD: f64 = 32.0;
const MAX_COL: f64 = 1040.0;
const BAND: f64 = 76.0;
const TEMPLATE: (f64, f64) = (112.0, 96.0);
const CARD: (f64, f64) = (176.0, 200.0);
const GAP: f64 = 16.0;
const MAX_CARDS: usize = 60;

fn rgb(hex: u32) -> Retained<NSColor> {
    let c = |shift: u32| f64::from((hex >> shift) & 0xff) / 255.0;
    NSColor::colorWithSRGBRed_green_blue_alpha(c(16), c(8), c(0), 1.0)
}

define_class!(
    /// The scrolled content: flipped, and arranges its subviews whenever its size changes.
    // SAFETY: NSView may be subclassed; the ivar needs no special Drop handling.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxDocsHomeCanvas"]
    #[ivars = RefCell<Option<Rc<dyn Fn(&NSView)>>>]
    struct Canvas;

    impl Canvas {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(setFrameSize:))]
        fn set_frame_size(&self, size: NSSize) {
            // SAFETY: the superclass implementation with the same argument.
            let () = unsafe { msg_send![super(self), setFrameSize: size] };
            let f = self.ivars().borrow().clone();
            if let Some(f) = f {
                f(self);
            }
        }
    }
);

struct DocCard {
    id: Uuid,
    title: String,
    view: Retained<NSBox>,
}

struct State {
    window: u64,
    cx: Rc<AppContext>,
    canvas: Retained<Canvas>,
    band: Retained<NSBox>,
    rule: Retained<NSBox>,
    logo: Retained<NSBox>,
    name: Retained<NSTextField>,
    pill: Retained<NSBox>,
    search: Retained<NSSearchField>,
    heading_new: Retained<NSTextField>,
    import: Retained<NSButton>,
    templates: Vec<Retained<NSBox>>,
    heading_recent: Retained<NSTextField>,
    empty: Retained<NSTextField>,
    docs: RefCell<Vec<DocCard>>,
    /// Bindings of the fixed controls, and of the cards (reset when they are rebuilt).
    target: Retained<FnTarget>,
    card_target: Retained<FnTarget>,
}

/// One home screen (one per shown home tab).
pub struct Home {
    pub root: Retained<NSScrollView>,
    state: Rc<State>,
}

fn label(cx: &AppContext, text: &str, size: Text, weight: Weight, ink: u32) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(&NSString::from_str(text), cx.mtm);
    cx.typography.set_role_font(&l, Role::Ui, size, weight);
    l.setTextColor(Some(&rgb(ink)));
    l
}

fn white_box(mtm: MainThreadMarker, radius: f64, border: bool) -> Retained<NSBox> {
    let b = NSBox::new(mtm);
    b.setBoxType(NSBoxType::Custom);
    b.setTitlePosition(NSTitlePosition::NoTitle);
    b.setCornerRadius(radius);
    b.setBorderWidth(if border { 1.0 } else { 0.0 });
    b.setBorderColor(&rgb(0xdadce0));
    b.setFillColor(&rgb(0xffffff));
    b.setContentViewMargins(NSSize::new(0.0, 0.0));
    b
}

fn frame(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

/// A transparent button over a card: the click, the right-click menu and the VoiceOver label.
fn overlay(mtm: MainThreadMarker, size: (f64, f64), label: &str) -> Retained<NSButton> {
    let b = button("", mtm);
    b.setBordered(false);
    b.setTransparent(true);
    b.setFrame(frame(0.0, 0.0, size.0, size.1));
    b.setAccessibilityLabel(Some(&NSString::from_str(label)));
    b.setToolTip(Some(&NSString::from_str(label)));
    b
}

/// A plain push button (no target yet; `FnTarget::bind` sets it).
pub(super) fn button(title: &str, mtm: MainThreadMarker) -> Retained<NSButton> {
    // SAFETY: a plain button on the main thread; target and action are bound by the caller.
    unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(title), None, None, mtm) }
}

fn symbol(name: &str, label: &str) -> Option<Retained<NSImage>> {
    NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), Some(&NSString::from_str(label)))
}

impl Home {
    pub fn build(cx: &Rc<AppContext>, window: u64) -> Rc<Home> {
        let mtm = cx.mtm;
        let aqua = NSAppearance::appearanceNamed(unsafe { NSAppearanceNameAqua });
        let fill = NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable;

        let root = NSScrollView::initWithFrame(NSScrollView::alloc(mtm), frame(0.0, 0.0, 900.0, 640.0));
        root.setAutoresizingMask(fill);
        root.setHasVerticalScroller(true);
        root.setHasHorizontalScroller(false);
        root.setAutomaticallyAdjustsContentInsets(false);
        root.setContentInsets(objc2_foundation::NSEdgeInsets { top: 0.0, left: 0.0, bottom: 0.0, right: 0.0 });
        root.setAutohidesScrollers(true);
        root.setDrawsBackground(true);
        root.setBackgroundColor(&rgb(0xf1f3f4));
        root.setAppearance(aqua.as_deref());
        root.setAccessibilityLabel(Some(&NSString::from_str("Onyx Docs home")));

        // SAFETY: NSView's designated initialiser on the freshly allocated subclass.
        let canvas: Retained<Canvas> = unsafe {
            let c = Canvas::alloc(mtm).set_ivars(RefCell::default());
            msg_send![super(c), initWithFrame: frame(0.0, 0.0, 900.0, 640.0)]
        };
        canvas.setAutoresizingMask(NSAutoresizingMaskOptions::ViewWidthSizable);

        let band = white_box(mtm, 0.0, false);
        canvas.addSubview(&band);
        let rule = NSBox::new(mtm);
        rule.setBoxType(NSBoxType::Custom);
        rule.setTitlePosition(NSTitlePosition::NoTitle);
        rule.setBorderWidth(0.0);
        rule.setFillColor(&rgb(0xe3e3e3));
        canvas.addSubview(&rule);
        // The blue doc icon and the title, as in the mockup's header.
        let logo = white_box(mtm, 4.0, false);
        logo.setFillColor(&rgb(0x4f86f7));
        if let Some(img) = symbol("text.alignleft", "Onyx Docs") {
            let iv = NSImageView::imageViewWithImage(&img, mtm);
            iv.setContentTintColor(Some(&rgb(0xffffff)));
            iv.setFrame(frame(7.0, 6.0, 18.0, 18.0));
            iv.setAccessibilityElement(false);
            logo.contentView().expect("box content view").addSubview(&iv);
        }
        canvas.addSubview(&logo);
        let name = label(cx, "Onyx Docs", Text::Heading, Weight::Regular, 0x202124);
        canvas.addSubview(&name);
        let pill = white_box(mtm, 23.0, false);
        pill.setFillColor(&rgb(0xf1f3f4));
        canvas.addSubview(&pill);
        let search_field = NSSearchField::initWithFrame(NSSearchField::alloc(mtm), frame(0.0, 0.0, 400.0, 36.0));
        search_field.setBordered(false);
        search_field.setBezeled(false);
        search_field.setDrawsBackground(false);
        search_field.setFocusRingType(objc2_app_kit::NSFocusRingType::None);
        search_field.setPlaceholderString(Some(&NSString::from_str("Search your docs")));
        search_field.setSendsSearchStringImmediately(true);
        search_field.setAccessibilityLabel(Some(&NSString::from_str("Search docs")));
        cx.typography.set_role_font(&search_field, Role::Ui, Text::Body, Weight::Regular);
        canvas.addSubview(&search_field);

        let heading_new = label(cx, "Start a new doc", Text::Title, Weight::Medium, 0x202124);
        canvas.addSubview(&heading_new);
        let import = button("", mtm);
        import.setBordered(false);
        let font = cx.typography.font_for(Role::Ui, Text::Body, Weight::Regular);
        import.setAttributedTitle(&crate::features::window::colored("Import from Word…", &font, &rgb(0x444746)));
        import.setAccessibilityLabel(Some(&NSString::from_str("Import from Word")));
        canvas.addSubview(&import);

        let target = FnTarget::new(mtm);
        let card_target = FnTarget::new(mtm);
        let mut templates = Vec::new();
        for t in Template::ALL {
            let b = white_box(mtm, 8.0, true);
            let content = b.contentView().expect("box content view");
            if let Some(img) = symbol(t.symbol(), t.name()) {
                let iv = NSImageView::imageViewWithImage(&img, mtm);
                iv.setContentTintColor(Some(&rgb(0x1a73e8)));
                iv.setFrame(frame((TEMPLATE.0 - 32.0) / 2.0, 44.0, 32.0, 32.0));
                iv.setAccessibilityElement(false);
                content.addSubview(&iv);
            }
            let name = label(cx, t.name(), Text::Body, Weight::Regular, 0x202124);
            name.setAlignment(NSTextAlignment::Center);
            name.setFrame(frame(4.0, 14.0, TEMPLATE.0 - 8.0, 22.0));
            content.addSubview(&name);
            let btn = overlay(mtm, TEMPLATE, &format!("New {} doc", t.name().to_lowercase()));
            content.addSubview(&btn);
            let w = window;
            target.bind(&btn, move |_| {
                if let Some(b) = crate::features::window::find(w) {
                    create(&b, t);
                }
            });
            canvas.addSubview(&b);
            templates.push(b);
        }
        let heading_recent = label(cx, "Recent docs", Text::Title, Weight::Medium, 0x202124);
        canvas.addSubview(&heading_recent);
        let empty = label(cx, "No docs yet. Start one above, or import a Word file.", Text::Body, Weight::Regular, 0x5f6368);
        canvas.addSubview(&empty);

        let state = Rc::new(State {
            window,
            cx: cx.clone(),
            canvas: canvas.clone(),
            band,
            rule,
            logo,
            name,
            pill,
            search: search_field,
            heading_new,
            import,
            templates,
            heading_recent,
            empty,
            docs: RefCell::default(),
            target,
            card_target,
        });
        let weak = Rc::downgrade(&state);
        let w = weak.clone();
        state.target.bind(&state.search, move |c: &NSControl| {
            if let Some(s) = w.upgrade() {
                filter(&s, &c.stringValue().to_string());
            }
        });
        let w = weak.clone();
        state.target.bind(&state.import, move |_| {
            if let Some(s) = w.upgrade() {
                pick_import(&s);
            }
        });
        let arrange_state = weak.clone();
        *canvas.ivars().borrow_mut() = Some(Rc::new(move |_| {
            if let Some(s) = arrange_state.upgrade() {
                arrange(&s);
            }
        }));
        rebuild(&state);
        root.setDocumentView(Some(&canvas));
        Rc::new(Home { root, state })
    }

    /// Reads the docs again (a doc was renamed or deleted, or the home was shown again).
    pub fn reload(&self) {
        rebuild(&self.state);
    }

    /// Self-test: the titles of the cards that are showing.
    #[allow(dead_code, reason = "the self-test")]
    pub fn shown_titles(&self) -> Vec<String> {
        self.state.docs.borrow().iter().filter(|c| !c.view.isHidden()).map(|c| c.title.clone()).collect()
    }

    /// Self-test: types `q` in the search field.
    #[allow(dead_code, reason = "the self-test")]
    pub fn search_for(&self, q: &str) {
        self.state.search.setStringValue(&NSString::from_str(q));
        filter(&self.state, q);
    }

    /// Self-test: the frames of the controls that must be on screen, in the canvas's coordinates.
    #[allow(dead_code, reason = "the self-test")]
    pub fn parts(&self) -> Vec<(&'static str, NSRect)> {
        let s = &self.state;
        vec![
            ("search", s.search.frame()),
            ("new heading", s.heading_new.frame()),
            ("import", s.import.frame()),
            ("template row", s.templates.first().map_or(NSRect::ZERO, |t| t.frame())),
            ("recent heading", s.heading_recent.frame()),
        ]
    }
}

fn filter(s: &State, q: &str) {
    let full: Vec<Uuid> = if q.trim().is_empty() {
        Vec::new()
    } else {
        search::find_in(&s.cx.data_dir, q).into_iter().filter_map(|m| Uuid::parse_str(&m.uuid).ok()).collect()
    };
    for c in s.docs.borrow().iter() {
        c.view.setHidden(!(q.trim().is_empty() || home::matches(&c.title, q) || full.contains(&c.id)));
    }
    arrange(s);
}

fn rebuild(s: &State) {
    for c in s.docs.borrow_mut().drain(..) {
        c.view.removeFromSuperview();
    }
    s.card_target.reset();
    let now = store::now_ms();
    let cards: Vec<DocCard> = home::recent(&s.cx).into_iter().take(MAX_CARDS).map(|e| DocCard { id: e.id, title: e.title.clone(), view: doc_card(s, &e, now) }).collect();
    for c in &cards {
        s.canvas.addSubview(&c.view);
    }
    *s.docs.borrow_mut() = cards;
    filter(s, &s.search.stringValue().to_string());
}

fn doc_card(s: &State, e: &Entry, now: i64) -> Retained<NSBox> {
    let (cx, mtm) = (&*s.cx, s.cx.mtm);
    let b = white_box(mtm, 8.0, true);
    let content = b.contentView().expect("box content view");
    let plain = store::read_text(cx, e.id).map(|t| t.string().to_string()).unwrap_or_default();
    let prev = label(cx, &home::preview(&plain, 5, 34), Text::Caption, Weight::Regular, 0x5f6368);
    prev.setMaximumNumberOfLines(5);
    prev.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
    prev.setFrame(frame(12.0, 74.0, CARD.0 - 24.0, CARD.1 - 74.0 - 12.0));
    prev.setAccessibilityElement(false);
    content.addSubview(&prev);
    let line = NSBox::new(mtm);
    line.setBoxType(NSBoxType::Separator);
    line.setFrame(frame(0.0, 66.0, CARD.0, 1.0));
    content.addSubview(&line);
    let title = label(cx, &e.title, Text::Body, Weight::Medium, 0x202124);
    title.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
    title.setFrame(frame(12.0, 38.0, CARD.0 - 24.0, 22.0));
    title.setAccessibilityElement(false);
    content.addSubview(&title);
    let when = label(cx, &format!("Opened {}", home::ago(now, e.last_used())), Text::Caption, Weight::Regular, 0x5f6368);
    when.setFrame(frame(12.0, 14.0, CARD.0 - 24.0, 18.0));
    when.setAccessibilityElement(false);
    content.addSubview(&when);

    let btn = overlay(mtm, CARD, &format!("Open {}", e.title));
    let (w, id, name) = (s.window, e.id, e.title.clone());
    s.card_target.bind(&btn, move |_| open(w, id, false));
    let menu = NSMenu::new(mtm);
    for (text, act) in [("Open", 0), ("Open in a new tab", 1), ("Rename…", 2), ("Delete…", 3)] {
        // SAFETY: a plain menu item with no action yet; `bind_item` sets its target and action.
        let item = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &NSString::from_str(text), None, &NSString::from_str("")) };
        let name = name.clone();
        s.card_target.bind_item(&item, move || match act {
            0 => open(w, id, false),
            1 => open(w, id, true),
            2 => rename_sheet(w, id, &name),
            _ => delete_sheet(w, id, &name),
        });
        menu.addItem(&item);
    }
    // SAFETY: the menu is owned by the button from here on.
    unsafe { btn.setMenu(Some(&menu)) };
    content.addSubview(&btn);
    b
}

/// Lays everything out for the canvas's width and sets its height.
fn arrange(s: &State) {
    let canvas = &s.canvas;
    let w = canvas.frame().size.width;
    let col = (w - 2.0 * PAD).clamp(200.0, MAX_COL);
    let x0 = ((w - col) / 2.0).max(PAD.min(w / 4.0));
    s.band.setFrame(frame(0.0, 0.0, w, BAND));
    s.rule.setFrame(frame(0.0, BAND - 1.0, w, 1.0));
    s.logo.setFrame(frame(x0, (BAND - 40.0) / 2.0, 32.0, 40.0));
    s.name.sizeToFit();
    let nw = s.name.frame().size.width;
    s.name.setFrame(frame(x0 + 48.0, (BAND - 26.0) / 2.0, nw, 26.0));
    let px = x0 + 48.0 + nw + 40.0;
    let pw = (x0 + col - px).clamp(120.0, 640.0);
    s.pill.setFrame(frame(px, (BAND - 46.0) / 2.0, pw, 46.0));
    s.search.setFrame(frame(px + 14.0, (BAND - 20.0) / 2.0, pw - 28.0, 20.0));

    let mut y = BAND + 28.0;
    s.heading_new.sizeToFit();
    s.heading_new.setFrame(frame(x0, y, s.heading_new.frame().size.width, 24.0));
    s.import.sizeToFit();
    let iw = s.import.frame().size.width + 24.0;
    s.import.setFrame(frame(x0 + col - iw, y - 6.0, iw, 32.0));
    y += 36.0;
    // The template row wraps when the window is narrow.
    let per = (((col + GAP) / (TEMPLATE.0 + GAP)).floor() as usize).max(1);
    for (i, t) in s.templates.iter().enumerate() {
        let (r, c) = (i / per, i % per);
        t.setFrame(frame(x0 + c as f64 * (TEMPLATE.0 + GAP), y + r as f64 * (TEMPLATE.1 + GAP), TEMPLATE.0, TEMPLATE.1));
    }
    y += s.templates.len().div_ceil(per) as f64 * (TEMPLATE.1 + GAP) + 16.0;

    s.heading_recent.sizeToFit();
    s.heading_recent.setFrame(frame(x0, y, s.heading_recent.frame().size.width, 24.0));
    y += 36.0;
    let docs = s.docs.borrow();
    let visible: Vec<&DocCard> = docs.iter().filter(|c| !c.view.isHidden()).collect();
    s.empty.setHidden(!visible.is_empty());
    s.empty.sizeToFit();
    s.empty.setFrame(frame(x0, y, col, 22.0));
    s.empty.setStringValue(&NSString::from_str(if docs.is_empty() {
        "No docs yet. Start one above, or import a Word file."
    } else {
        "No docs match that search."
    }));
    let cols = (((col + GAP) / (CARD.0 + GAP)).floor() as usize).max(1);
    for (i, c) in visible.iter().enumerate() {
        let (r, k) = (i / cols, i % cols);
        c.view.setFrame(frame(x0 + k as f64 * (CARD.0 + GAP), y + r as f64 * (CARD.1 + GAP), CARD.0, CARD.1));
    }
    if !visible.is_empty() {
        y += visible.len().div_ceil(cols) as f64 * (CARD.1 + GAP);
    } else {
        y += 30.0;
    }
    let clip_h = // SAFETY: reads the clip view the canvas sits in.
    unsafe { canvas.superview() }.map_or(0.0, |v| v.bounds().size.height);
    let h = (y + PAD / 2.0).max(clip_h);
    if (canvas.frame().size.height - h).abs() > 0.5 {
        canvas.setFrameSize(NSSize::new(w, h));
    }
}

/// A new doc from template `t`, in a new tab.
pub fn create(b: &crate::features::window::Browser, t: Template) {
    if b.controller.borrow().is_private() {
        return b.toast("Docs aren't available in private windows.");
    }
    match t.title() {
        None => super::new_doc(b),
        Some(title) => {
            super::store::new_doc_from(&b.cx, &import::from_markdown(t.markdown()), title);
        }
    }
}

pub fn open(window: u64, id: Uuid, new_tab: bool) {
    let (Some(b), Some(url)) = (crate::features::window::find(window), super::doc_url(id)) else { return };
    if new_tab {
        b.open_tab(url);
    } else {
        super::open_url(&b, &url);
    }
}

fn reload_home(window: u64) {
    if let Some(h) = super::home_of_window(window) {
        h.reload();
    }
    super::sidebar::refresh_all();
}

fn alert_text(cx: &AppContext, title: &str, detail: &str, ok: &str) -> Retained<NSAlert> {
    let a = NSAlert::new(cx.mtm);
    a.setMessageText(&NSString::from_str(title));
    if !detail.is_empty() {
        a.setInformativeText(&NSString::from_str(detail));
    }
    a.addButtonWithTitle(&NSString::from_str(ok));
    a.addButtonWithTitle(&NSString::from_str("Cancel"));
    a
}

fn rename_sheet(window: u64, id: Uuid, current: &str) {
    let Some(b) = crate::features::window::find(window) else { return };
    let cx = b.cx.clone();
    let a = alert_text(&cx, "Rename doc", "", "Rename");
    let field = NSTextField::initWithFrame(NSTextField::alloc(cx.mtm), frame(0.0, 0.0, 280.0, 24.0));
    field.setStringValue(&NSString::from_str(current));
    field.setAccessibilityLabel(Some(&NSString::from_str("Doc name")));
    a.setAccessoryView(Some(&field));
    let f = field.clone();
    crate::features::window::sheet::alert(&a, cx.mtm, move |r| {
        let name = f.stringValue().to_string();
        if r == 1000 && !name.trim().is_empty() {
            rename_doc(&cx, id, name.trim());
            reload_home(window);
        }
    });
}

/// Gives doc `id` a new title everywhere: its file, its open editor and tab, and the search index.
pub fn rename_doc(cx: &AppContext, id: Uuid, title: &str) {
    let mut m = store::load_meta(cx, id);
    m.title = title.to_owned();
    store::save_meta(cx, id, &m);
    if let Some(text) = store::read_text(cx, id) {
        search::index(&id.to_string(), title, &text.string().to_string());
    }
    let tab = super::TABS.with(|t| t.borrow().iter().find(|(_, d)| d.doc == id).map(|(tab, d)| (*tab, d.editor.borrow().clone())));
    if let Some((tab, ed)) = tab {
        if let Some(ed) = ed {
            ed.meta.borrow_mut().title = title.to_owned();
        }
        super::set_tab_title(cx, tab, title);
    }
}

fn delete_sheet(window: u64, id: Uuid, title: &str) {
    let Some(b) = crate::features::window::find(window) else { return };
    let cx = b.cx.clone();
    let a = alert_text(&cx, &format!("Delete \u{201c}{title}\u{201d}?"), "The doc and its version history are deleted. This can't be undone.", "Delete");
    a.setAlertStyle(objc2_app_kit::NSAlertStyle::Warning);
    crate::features::window::sheet::alert(&a, cx.mtm, move |r| {
        if r == 1000 {
            delete_doc(window, id);
        }
    });
}

/// Closes doc `id`'s tab (if open) and deletes its files.
pub fn delete_doc(window: u64, id: Uuid) {
    if let Some(b) = crate::features::window::find(window)
        && let Some(tab) = super::tab_of_doc(&b, id)
    {
        let _ = b.controller.borrow_mut().close(tab);
    }
    // After the closed tab's editor has saved for the last time.
    crate::later(150, move || {
        let Some(cx) = crate::context::context() else { return };
        store::delete_files(&cx, id);
        search::remove(&id.to_string());
        home::forget_opened(&cx, id);
        reload_home(window);
    });
}

fn pick_import(s: &State) {
    let panel = NSOpenPanel::openPanel(s.cx.mtm);
    panel.setMessage(Some(&NSString::from_str("Choose a Word, Rich Text or Markdown file to open as a doc")));
    let types: Vec<Retained<NSString>> = import::EXTENSIONS.iter().map(|e| NSString::from_str(e)).collect();
    #[allow(deprecated, reason = "extension filtering without UTType")]
    panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&types)));
    let shown = panel.clone();
    crate::features::window::sheet::panel(&panel, s.cx.mtm, move |chosen| {
        if let Some(path) = chosen.then(|| shown.URL().and_then(|u| u.path())).flatten() {
            import::open_path(std::path::Path::new(&path.to_string()));
        }
    });
}
