//! The strip itself: the row holding the space switcher, the favourites, the scrolling tabs and
//! the "+" button, and the reorder drag. Every tab action goes through the controller.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{
    NSAccessibility, NSButton, NSDraggingInfo, NSEventModifierFlags, NSImage, NSLayoutAttribute,
    NSLayoutConstraint, NSLayoutConstraintOrientation, NSStackView, NSStackViewDistribution, NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{NSEdgeInsets, NSNotification, NSPoint, NSRect, NSSize, NSString, ns_string};
use onyx_browser::Controller;
use onyx_core::model::Parent;
use onyx_core::tab_strip as geo;
use onyx_core::tree::TabTree;
use uuid::Uuid;

use super::tab::{StripScroll, StripSheet, StripTab};
use crate::features::favicons::Favicons;
use crate::features::sidebar::hover_box::HoverBox;
use crate::features::spaces::{bar, icons};
use crate::features::window::layout::DragObserver;
use crate::features::window::look::color;
use crate::features::window::theme_look::Tone;

/// The view `v` sits in, if any.
fn parent(v: &NSView) -> Option<Retained<NSView>> {
    // SAFETY: a plain property getter, on the main thread (the strip is main-thread only).
    unsafe { v.superview() }
}

/// Height of the strip at the default tab density.
pub const STRIP_HEIGHT: f64 = 40.0;

/// Height of the strip now: scaled by the tab density (and a theme's row height) like the
/// sidebar's rows.
pub fn strip_height() -> f64 {
    (STRIP_HEIGHT * crate::features::window::theme_look::look().row_height
        / onyx_core::theme::overrides::BASE_ROW_HEIGHT)
        .round()
}
/// Space above the tabs.
const TOP_MARGIN: f64 = 6.0;

struct Entry {
    id: Uuid,
    parent: Parent,
    pinned: bool,
    view: Retained<StripTab>,
}

pub(super) struct Inner {
    mtm: MainThreadMarker,
    controller: Rc<RefCell<Controller>>,
    favicons: Rc<Favicons>,
    root: Retained<NSStackView>,
    left: Retained<NSStackView>,
    favs: Retained<NSStackView>,
    plus: Retained<NSView>,
    scroll_w: Retained<NSLayoutConstraint>,
    switcher: RefCell<Option<Retained<NSView>>>,
    scroll: Retained<StripScroll>,
    doc: Retained<StripSheet>,
    height: Retained<NSLayoutConstraint>,
    scroll_h: Retained<NSLayoutConstraint>,
    entries: RefCell<Vec<Entry>>,
    /// Pinned tabs, the space switcher and the favourites: only in the horizontal layout (in
    /// "both" the sidebar has them).
    extras: Cell<bool>,
    last_selected: Cell<Option<Uuid>>,
    observers: RefCell<Vec<DragObserver>>,
    /// The thin accent line that shows where a dragged tab or link would land.
    marker: Retained<NSView>,
}

pub struct TabStrip {
    inner: Rc<Inner>,
}

fn plain(mtm: MainThreadMarker, symbol: &str, label: &str, cmd: &str) -> Retained<NSView> {
    let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
        &NSString::from_str(symbol),
        Some(&NSString::from_str(label)),
    )
    .expect("SF Symbol exists");
    boxed(mtm, &bar::command_button(mtm, &image, cmd, label))
}

fn boxed(mtm: MainThreadMarker, b: &NSButton) -> Retained<NSView> {
    b.setContentTintColor(Some(&color(Tone::Ink2)));
    Retained::into_super(HoverBox::wrap(mtm, b))
}

/// The tabs of `parent` and everything nested under them, folders left out.
fn collect(tree: &TabTree, parent: &Parent, pinned: bool, out: &mut Vec<(Uuid, Parent, bool)>) {
    for item in tree.children(parent) {
        if !item.is_folder() {
            out.push((item.id, item.parent.clone(), pinned));
        }
        collect(tree, &Parent::Folder { item_id: item.id }, pinned, out);
    }
}

impl TabStrip {
    pub fn new(
        mtm: MainThreadMarker,
        controller: Rc<RefCell<Controller>>,
        favicons: Rc<Favicons>,
    ) -> TabStrip {
        let root = NSStackView::new(mtm);
        root.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        root.setAlignment(NSLayoutAttribute::CenterY);
        root.setSpacing(6.0);
        root.setTranslatesAutoresizingMaskIntoConstraints(false);
        root.setAccessibilityLabel(Some(ns_string!("Tab strip")));
        let left = NSStackView::new(mtm);
        left.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        left.setSpacing(2.0);
        let favs = NSStackView::new(mtm);
        favs.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        favs.setSpacing(2.0);
        let spacer = StripSheet::new(mtm, std::rc::Weak::new(), true);
        spacer.setContentHuggingPriority_forOrientation(1.0, NSLayoutConstraintOrientation::Horizontal);
        spacer.setContentCompressionResistancePriority_forOrientation(1.0, NSLayoutConstraintOrientation::Horizontal);
        let scroll = StripScroll::new(mtm);
        scroll.setHasHorizontalScroller(false);
        scroll.setHasVerticalScroller(false);
        scroll.setDrawsBackground(false);
        scroll.setAutomaticallyAdjustsContentInsets(false);
        scroll.setPostsFrameChangedNotifications(true);
        scroll.setAccessibilityLabel(Some(ns_string!("Tabs")));
        let doc = StripSheet::new(mtm, std::rc::Weak::new(), false);
        scroll.setDocumentView(Some(&doc));
        let scroll_h = scroll.heightAnchor().constraintEqualToConstant(strip_height());
        scroll_h.setActive(true);
        // The tabs are as wide as they need (set when they are placed), so "+" follows the last.
        let scroll_w = scroll.widthAnchor().constraintEqualToConstant(0.0);
        scroll_w.setActive(true);
        let plus = plain(mtm, "plus", "New tab", "palette:new-tab");
        root.setDistribution(NSStackViewDistribution::Fill);
        for v in [&*left as &NSView, &scroll, &plus, &spacer, &favs] {
            root.addArrangedSubview(v);
        }
        root.setPostsFrameChangedNotifications(true);
        let height = root.heightAnchor().constraintEqualToConstant(strip_height());
        let inner = Rc::new(Inner {
            mtm,
            controller,
            favicons,
            root,
            left,
            favs,
            plus,
            scroll_w,
            switcher: RefCell::new(None),
            scroll,
            doc,
            height,
            scroll_h,
            entries: RefCell::new(Vec::new()),
            extras: Cell::new(false),
            last_selected: Cell::new(None),
            observers: RefCell::new(Vec::new()),
            marker: NSView::new(mtm),
        });
        inner.doc.set_strip(Rc::downgrade(&inner));
        for v in inner.root.arrangedSubviews().iter() {
            if let Ok(gap) = v.downcast::<StripSheet>() {
                gap.set_strip(Rc::downgrade(&inner));
            }
        }
        inner.set_lights_inset(0.0);
        // The tabs lay out again when the strip is resized.
        let weak = Rc::downgrade(&inner);
        let block = block2::RcBlock::new(move |_n: std::ptr::NonNull<NSNotification>| {
            if let Some(i) = weak.upgrade() {
                i.tile();
            }
        });
        // SAFETY: the name is an immutable extern static; the block is retained by the centre
        // until the `DragObserver` (dropped with the strip) removes the observer.
        let o = unsafe {
            objc2_foundation::NSNotificationCenter::defaultCenter()
                .addObserverForName_object_queue_usingBlock(
                    Some(objc2_app_kit::NSViewFrameDidChangeNotification),
                    Some(&inner.root),
                    None,
                    &block,
                )
        };
        inner.observers.borrow_mut().push(DragObserver::new(o));
        TabStrip { inner }
    }

    pub fn view(&self) -> Retained<NSView> {
        Retained::into_super(self.inner.root.clone())
    }

    /// Puts the strip along the top of `holder`.
    pub fn attach(&self, holder: &NSView) {
        let i = &self.inner;
        if parent(&i.root).is_some() {
            return;
        }
        holder.addSubview(&i.root);
        i.root.topAnchor().constraintEqualToAnchor(&holder.topAnchor()).setActive(true);
        i.root.leadingAnchor().constraintEqualToAnchor(&holder.leadingAnchor()).setActive(true);
        i.root.trailingAnchor().constraintEqualToAnchor(&holder.trailingAnchor()).setActive(true);
        i.height.setActive(true);
        i.reload();
    }

    pub fn detach(&self) {
        self.inner.root.removeFromSuperview();
    }

    pub fn is_shown(&self) -> bool {
        parent(&self.inner.root).is_some()
    }

    /// Pinned tabs, the space switcher and the favourites show on the strip.
    pub fn set_extras(&self, on: bool) {
        if self.inner.extras.replace(on) != on {
            self.inner.reload();
        }
    }

    /// How far in from the strip's left edge its controls start, to clear the window buttons.
    pub fn set_lights_inset(&self, inset: f64) {
        self.inner.set_lights_inset(inset);
    }

    pub fn reload(&self) {
        self.inner.reload();
    }

    /// The strip's height follows the tab density: sets it and lays the tabs out again.
    pub fn refresh_height(&self) {
        let (i, h) = (&self.inner, strip_height());
        i.height.setConstant(h);
        i.scroll_h.setConstant(h);
        i.tile();
    }

    /// The space switcher (a menu opens from it).
    pub fn switcher(&self) -> Retained<NSView> {
        self.inner
            .switcher
            .borrow()
            .clone()
            .unwrap_or_else(|| Retained::into_super(self.inner.left.clone()))
    }

    /// Whether a swipe that begins at `point` (window coordinates) is the space swipe's: over
    /// the strip while its tabs all fit (else the swipe scrolls them).
    pub fn claims_swipe(&self, point: NSPoint) -> bool {
        let i = &self.inner;
        if i.root.isHiddenOrHasHiddenAncestor() {
            return false;
        }
        let p = i.root.convertPoint_fromView(point, None);
        let b = i.root.bounds();
        let inside = p.x >= 0.0 && p.y >= 0.0 && p.x < b.size.width && p.y < b.size.height;
        inside && i.doc.frame().size.width <= i.scroll.contentView().bounds().size.width + 0.5
    }

    /// The tabs on the strip, in order (for the self-test).
    pub fn tab_ids(&self) -> Vec<Uuid> {
        self.inner.entries.borrow().iter().map(|e| e.id).collect()
    }

    /// Shows the drop marker where a drag at `x` would land (self-test); `None` hides it.
    pub fn show_drop_marker(&self, x: Option<f64>) {
        self.inner.show_marker(x);
    }

    /// A tab's view (for the self-test).
    pub fn tab_view(&self, id: Uuid) -> Option<Retained<StripTab>> {
        let entries = self.inner.entries.borrow();
        entries.iter().find(|e| e.id == id).map(|e| e.view.clone())
    }

    /// The tab strip's shown row and its parts' frames in window coordinates (self-test).
    pub fn controls(&self) -> Vec<(String, NSRect)> {
        let i = &self.inner;
        let mut out = Vec::new();
        for v in i.left.arrangedSubviews().iter() {
            out.push(("left".to_string(), v.convertRect_toView(v.bounds(), None)));
        }
        let s = &i.scroll;
        out.push(("tabs".to_string(), s.convertRect_toView(s.bounds(), None)));
        for (name, stack) in [("plus", None), ("favourite", Some(&i.favs))] {
            let views: Vec<Retained<NSView>> = match stack {
                Some(f) => f.arrangedSubviews().iter().collect(),
                None => vec![i.plus.clone()],
            };
            for v in views {
                out.push((name.to_string(), v.convertRect_toView(v.bounds(), None)));
            }
        }
        out
    }

    /// Plays a click on `id`.
    pub fn click(&self, id: Uuid) {
        self.inner.press(id, NSEventModifierFlags::empty());
    }

    /// Whether the tabs reach past the strip (so it scrolls).
    pub fn scrolls(&self) -> bool {
        let i = &self.inner;
        i.doc.frame().size.width > i.scroll.contentView().bounds().size.width + 0.5
    }
}

impl Inner {
    fn set_lights_inset(&self, inset: f64) {
        self.root.setEdgeInsets(NSEdgeInsets {
            top: 0.0,
            left: inset.max(8.0),
            bottom: 0.0,
            right: 8.0,
        });
    }

    /// What a drag of tab `id` carries: its own id, and its link for other apps.
    pub(super) fn pasteboard_item(&self, id: Uuid) -> Option<Retained<objc2_app_kit::NSPasteboardItem>> {
        let c = self.controller.borrow();
        c.tree().item(id)?;
        Some(crate::features::sidebar::tab_pasteboard_item(&c, id))
    }

    /// Shows the drop marker where a drag at `x` (doc coordinates, `f64::MAX` for the gap) would
    /// land, or hides it.
    pub(super) fn show_marker(&self, x: Option<f64>) {
        let m = &self.marker;
        let Some(x) = x else {
            m.removeFromSuperview();
            return;
        };
        let entries = self.entries.borrow();
        let k = entries.iter().filter(|e| e.view.frame().origin.x + e.view.frame().size.width / 2.0 < x).count();
        let edge = match (k.checked_sub(1).and_then(|i| entries.get(i)), entries.get(k)) {
            (Some(prev), _) => prev.view.frame().origin.x + prev.view.frame().size.width,
            (None, Some(next)) => next.view.frame().origin.x,
            (None, None) => 0.0,
        };
        let h = self.doc.bounds().size.height;
        m.setFrame(NSRect::new(NSPoint::new((edge - 1.0).max(0.0), 6.0), NSSize::new(2.0, (h - 12.0).max(0.0))));
        m.setWantsLayer(true);
        if let Some(layer) = m.layer() {
            layer.setBackgroundColor(Some(&crate::features::window::look::accent().CGColor()));
            layer.setCornerRadius(1.0);
        }
        // SAFETY: reads the superview of a view only this strip touches, on the main thread.
        if unsafe { m.superview() }.is_none() {
            self.doc.addSubview(m);
        }
    }

    /// A tab or link let go at `x` (in the tabs' own coordinates): the tab moves there, the link
    /// opens there.
    pub(super) fn accept_drop(&self, info: &ProtocolObject<dyn NSDraggingInfo>, x: f64) -> bool {
        let entries = self.entries.borrow();
        let pinned = entries.iter().filter(|e| e.pinned).count();
        let k = entries.iter().filter(|e| e.view.frame().origin.x + e.view.frame().size.width / 2.0 < x).count();
        let dragged = crate::features::spaces::bar::dragged_ids(info);
        let space = self.controller.borrow().current_space();
        let section = if self.extras.get() && k < pinned && x != f64::MAX {
            Parent::Pinned { space_id: space }
        } else {
            Parent::Tabs { space_id: space }
        };
        let after = |skip: &[Uuid]| {
            entries[..k]
                .iter()
                .rev()
                .find(|e| e.parent == section && !skip.contains(&e.id))
                .map(|e| e.id)
        };
        if !dragged.is_empty() {
            let mut last = after(&dragged);
            let mut ok = false;
            for id in dragged {
                ok |= self.controller.borrow_mut().move_item(id, section.clone(), last).is_ok();
                last = Some(id);
            }
            return ok;
        }
        let Some(url) = crate::features::sidebar::dropped_url(&info.draggingPasteboard()) else {
            return false;
        };
        let after = after(&[]);
        drop(entries);
        self.controller.borrow_mut().open_url_at(url, section, after).is_ok()
    }

    /// The window this strip belongs to.
    fn browser(&self) -> Option<Rc<crate::features::window::Browser>> {
        crate::features::window::windows()
            .into_iter()
            .find(|b| Rc::ptr_eq(&b.controller, &self.controller))
    }

    /// A press on a tab selects it (the sidebar's click hooks first, as for a row).
    pub(super) fn press(&self, id: Uuid, flags: NSEventModifierFlags) {
        if let Some(b) = self.browser()
            && crate::features::FEATURES
                .iter()
                .any(|f| f.on_sidebar_click(&b.cx, id, flags))
        {
            return;
        }
        let _ = self.controller.borrow_mut().select(id);
    }

    /// Rebuilds the strip from the model, keeping the views of tabs that are still there.
    fn reload(self: &Rc<Self>) {
        if parent(&self.root).is_none() {
            return;
        }
        let c = self.controller.borrow();
        let space = c.current_space();
        let mut list = Vec::new();
        if self.extras.get() {
            collect(c.tree(), &Parent::Pinned { space_id: space }, true, &mut list);
        }
        collect(c.tree(), &Parent::Tabs { space_id: space }, false, &mut list);
        let mut old: HashMap<Uuid, Retained<StripTab>> = self
            .entries
            .borrow_mut()
            .drain(..)
            .map(|e| (e.id, e.view))
            .collect();
        let selected = c.selected();
        let mut entries = Vec::new();
        for (id, parent, pinned) in list {
            let Some(item) = c.tree().item(id) else { continue };
            let view = old.remove(&id).unwrap_or_else(|| {
                let v = StripTab::new(self.mtm, id, Rc::downgrade(self));
                self.doc.addSubview(&v);
                v
            });
            let title = crate::features::sidebar::row_title(&c, item);
            let icon = match (crate::features::spaces::item_icon(&c, item, 16.0), item.url()) {
                (Some(own), _) => own,
                (None, Some(url)) => self.favicons.row_icon(url, 16.0),
                (None, None) => NSImage::imageWithSystemSymbolName_accessibilityDescription(
                    ns_string!("globe"),
                    None,
                )
                .expect("SF Symbol exists"),
            };
            let on = selected == Some(id);
            let asleep = !on && self.browser().is_some_and(|b| !b.is_awake(id));
            let label = if asleep { format!("{title}, tab, asleep") } else { format!("{title}, tab") };
            let unread = c.is_unread(id);
            let label = if unread { format!("{label}, unread") } else { label };
            view.configure(&title, &icon, on, pinned, (asleep, unread), &label);
            entries.push(Entry { id, parent, pinned, view });
        }
        for (_, gone) in old {
            gone.removeFromSuperview();
        }
        *self.entries.borrow_mut() = entries;
        self.rebuild_left(&c);
        drop(c);
        self.tile();
        if self.last_selected.replace(selected) != selected {
            self.reveal(selected);
        }
    }

    /// The space switcher and the favourites, left of the tabs.
    fn rebuild_left(&self, c: &Controller) {
        for stack in [&self.left, &self.favs] {
            for v in stack.arrangedSubviews().iter() {
                v.removeFromSuperview();
            }
        }
        *self.switcher.borrow_mut() = None;
        self.left.setHidden(!self.extras.get());
        self.favs.setHidden(!self.extras.get());
        if !self.extras.get() {
            return;
        }
        let mtm = self.mtm;
        let tree = c.tree();
        if !c.is_private()
            && let Some(space) = tree.space(c.current_space())
        {
            let icon = icons::image(&space.icon_value(), 15.0, &icons::icons_dir(&crate::data_dir()), false);
            let b = bar::command_button(mtm, &icon, "spaces-menu", &format!("Spaces, {}", space.name));
            b.setToolTip(Some(&NSString::from_str(&space.name)));
            let v = boxed(mtm, &b);
            self.left.addArrangedSubview(&v);
            *self.switcher.borrow_mut() = Some(v);
        }
        let prefs = c.prefs();
        if let Some(home) = tree.favorites_home(c.current_space(), prefs.favorites_shared) {
            for f in tree.favorites(home).into_iter().take(prefs.favorites_max) {
                let title = f.display_title().to_string();
                let image = match (crate::features::spaces::item_icon(c, f, 16.0), f.url()) {
                    (Some(own), _) => own,
                    (None, Some(u)) => self.favicons.row_icon(u, 16.0),
                    (None, None) => continue,
                };
                let b = bar::command_button(mtm, &image, &format!("select:{}", f.id), &title);
                b.setToolTip(Some(&NSString::from_str(&title)));
                let menu = bar::row_menu(mtm, f.id);
                // SAFETY: the view keeps the menu; its items target `Target`, which lives forever.
                unsafe { b.setMenu(Some(&menu)) };
                self.favs.addArrangedSubview(&boxed(mtm, &b));
            }
        }
    }

    /// Places the tabs: as wide as Chrome's (equal, between the two limits), "+" right after
    /// the last, the favourites at the right end if they fit beside the tabs at their narrowest.
    fn tile(&self) {
        let entries = self.entries.borrow();
        let gaps = self.root.spacing();
        let width = |v: &NSView| v.fittingSize().width;
        let insets = self.root.edgeInsets();
        let mut taken = insets.left + insets.right + width(&self.plus) + gaps * 2.0;
        if self.extras.get() && !self.left.arrangedSubviews().is_empty() {
            taken += width(&self.left) + gaps;
        }
        let pinned = entries.iter().filter(|e| e.pinned).count();
        let loose = entries.len() - pinned;
        let favs_w = if self.favs.arrangedSubviews().is_empty() { 0.0 } else { width(&self.favs) + gaps };
        let room = self.root.frame().size.width - taken;
        let narrowest = vec![geo::MIN_W; loose];
        let fits = geo::total(&narrowest) + pinned as f64 * (geo::PINNED_W + geo::GAP) <= room - favs_w;
        self.favs.setHidden(!self.extras.get() || favs_w == 0.0 || !fits);
        let avail = if fits { room - favs_w } else { room };
        let loose_w = geo::loose_width(avail, pinned, loose);
        let all: Vec<f64> = entries.iter().map(|e| if e.pinned { geo::PINNED_W } else { loose_w }).collect();
        let total = geo::total(&all);
        let height = strip_height();
        let clip = NSSize::new(total.min(avail.max(0.0)), height);
        if (self.scroll_w.constant() - clip.width).abs() > 0.5 {
            self.scroll_w.setConstant(clip.width);
        }
        for ((e, left), w) in entries.iter().zip(geo::lefts(&all)).zip(&all) {
            e.view.place(NSRect::new(NSPoint::new(left, 0.0), NSSize::new(*w, height - TOP_MARGIN)));
        }
        self.size_doc(total, clip);
    }

    fn size_doc(&self, total: f64, clip: NSSize) {
        let size = NSSize::new(total.max(clip.width), clip.height);
        if (self.doc.frame().size.width - size.width).abs() > 0.5
            || (self.doc.frame().size.height - size.height).abs() > 0.5
        {
            self.doc.setFrameSize(size);
        }
    }

    /// Scrolls so tab `id` is in view (no animation).
    fn reveal(&self, id: Option<Uuid>) {
        let Some(frame) = id.and_then(|id| {
            self.entries.borrow().iter().find(|e| e.id == id).map(|e| e.view.frame())
        }) else {
            return;
        };
        let clip = self.scroll.contentView();
        let visible = clip.bounds();
        let mut x = visible.origin.x;
        if frame.origin.x < x {
            x = frame.origin.x - geo::GAP;
        } else if frame.origin.x + frame.size.width > x + visible.size.width {
            x = frame.origin.x + frame.size.width + geo::GAP - visible.size.width;
        }
        let max = (self.doc.frame().size.width - visible.size.width).max(0.0);
        clip.scrollToPoint(NSPoint::new(x.clamp(0.0, max), 0.0));
        self.scroll.reflectScrolledClipView(&clip);
    }
}
