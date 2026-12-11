//! The Layout settings applied to a window: the sidebar's width and side, and the three modes
//! (address field in the sidebar, in a top toolbar, or the sidebar starting hidden).
//! `onyx_core::layout::plan` decides; this moves the views.

use crate::features::tab_strip::strip_height;
use objc2::rc::Retained;
use objc2_foundation::{NSPoint, NSRect, NSSize};
use onyx_core::layout::{
    Edge, LayoutMode, LayoutSettings, SIDEBAR_MAX, SIDEBAR_MIN, TabLayout, clamp_width, plan,
};
use onyx_settings::Registry;

use super::{Browser, ChromeMode, look, set_chrome};

/// Height of the top toolbar in `SidebarToolbar` mode (the 34 pt address pill and its margins).
pub(crate) const TOOLBAR_HEIGHT: f64 = 46.0;
/// The identifier of a column beside the page (the assistant): the page makes room for it.
pub(crate) const SIDE_PANEL: &str = "onyx.side-panel";
/// A side panel's width when the window has room for it.
pub(crate) const SIDE_PANEL_WIDTH: f64 = 340.0;
/// Height of the toolbar under the tab strip (Chrome's two rows).
const CHROME_TOOLBAR: f64 = 40.0;
/// Height of the strip the traffic lights occupy over the page.
const LIGHTS_HEIGHT: f64 = 30.0;
/// Clear space kept between the zoom button's right edge and the first control beside it.
const LIGHTS_GAP: f64 = 10.0;
/// What the top row's items that never drop out need: back, forward, reload, "More" and the
/// gaps between them (each button is 30 pt, the gap 2 pt).
const NAV_MIN: f64 = 4.0 * 30.0 + 3.0 * 2.0;
/// The sidebar's side margins around its rows (12 on the left, 4 on the right).
const SIDE_MARGINS: f64 = 16.0;

/// A notification-centre observer that is removed when dropped.
pub(crate) struct DragObserver(
    Retained<objc2::runtime::ProtocolObject<dyn objc2_foundation::NSObjectProtocol>>,
);

impl DragObserver {
    pub(crate) fn new(
        o: Retained<objc2::runtime::ProtocolObject<dyn objc2_foundation::NSObjectProtocol>>,
    ) -> Self {
        Self(o)
    }
}

impl Drop for DragObserver {
    fn drop(&mut self) {
        // SAFETY: removing an observer this centre handed out.
        unsafe {
            objc2_foundation::NSNotificationCenter::defaultCenter().removeObserver(self.0.as_ref())
        };
    }
}

/// The saved layout settings (defaults for keys never set).
pub(crate) fn read(settings: &Registry) -> LayoutSettings {
    let text = |k: &str| {
        settings
            .value_json(k)
            .and_then(|v| v.as_str().map(str::to_owned))
    };
    LayoutSettings {
        mode: LayoutMode::from_setting(&text("layout.mode").unwrap_or_default()),
        tabs: TabLayout::from_setting(&text("layout.tabs").unwrap_or_default()),
        sidebar_right: settings
            .value_json("layout.sidebar_right")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        sidebar_width: settings
            .value_json("layout.sidebar_width")
            .and_then(|v| v.as_f64())
            .unwrap_or(f64::NAN),
        ..LayoutSettings::default()
    }
}

/// The view `v` sits in, if any.
fn parent_of(v: &objc2_app_kit::NSView) -> Option<Retained<objc2_app_kit::NSView>> {
    // SAFETY: a plain property getter, on the main thread (every caller holds a Browser).
    unsafe { v.superview() }
}

thread_local! {
    /// The self-test's pretend extra spread of the buttons (see `self_test::lights`).
    static TEST_SPREAD: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
}

/// Makes the layout read the yellow and green buttons `by` points (and twice that) further right
/// than they are, to check it against another Mac's button spacing. 0 turns it off.
pub(crate) fn set_test_lights_spread(by: f64) {
    TEST_SPREAD.with(|s| s.set(by));
}

impl Browser {
    /// Makes the window match `settings`: side, width, mode. Safe to call at any time and again
    /// with the same settings.
    pub(crate) fn apply_layout(&self, settings: &Registry) {
        self.sidebar.drop_frame_constraints();
        self.apply_chrome(settings);
        let ls = read(settings);
        let p = plan(&ls, false);
        let (mode, edge) = (ls.mode, p.sidebar_edge);
        self.place_sidebar(edge);
        // The strip first: the toolbar sits below it.
        self.place_strip(p.tabs_on_top, ls.tabs == TabLayout::Horizontal);
        self.place_toolbar((p.top_toolbar && mode == LayoutMode::SidebarToolbar) || p.tabs_on_top);
        self.arrange_toolbar(p.tabs_on_top);
        self.sidebar.set_tabs_listed(p.sidebar_lists_tabs);
        let slim = ls.tabs == TabLayout::Both;
        let slim_changed = crate::features::sidebar::set_slim(slim);
        self.set_sidebar_width(if slim {
            onyx_core::layout::SIDEBAR_SLIM
        } else {
            p.sidebar_width
        });
        if slim_changed {
            self.sidebar.reload();
        }
        // Collapsed mode starts (and stays, until turned off) with the sidebar hidden; compact
        // mode owns the hidden state while it is on.
        let compact = crate::features::split_view::compact::is_on(&self.cx);
        let hide = !p.sidebar_visible || compact;
        // Only a change of mode or of wanting it hidden moves the sidebar: any other layout
        // setting changing leaves a sidebar the user hid by hand (Cmd-S) alone.
        let tabs_changed = self.layout_tabs.replace(Some(ls.tabs)) != Some(ls.tabs);
        let mode_changed = (self.layout_mode.replace(Some(mode)) != Some(mode)) | tabs_changed;
        let hide_changed = self.layout_hidden.replace(hide) != hide;
        if mode_changed || hide_changed {
            set_chrome(
                &self.cx,
                if hide {
                    ChromeMode::Hidden
                } else {
                    ChromeMode::Docked
                },
                false,
            );
        }
        self.update_insets();
        crate::features::split_view::compact::edge_changed(&self.cx);
    }

    /// Which side of the window the sidebar is on.
    pub(crate) fn sidebar_edge(&self) -> Edge {
        let items = self.split.splitViewItems();
        if items.firstObject().is_some_and(|i| i == self.side) {
            Edge::Left
        } else {
            Edge::Right
        }
    }

    fn place_sidebar(&self, edge: Edge) {
        if self.sidebar_edge() == edge {
            return;
        }
        // A sidebar that was hidden stays hidden on its new side.
        let collapsed = self.side.isCollapsed();
        self.split.removeSplitViewItem(&self.side);
        match edge {
            Edge::Left => self.split.insertSplitViewItem_atIndex(&self.side, 0),
            Edge::Right => self.split.addSplitViewItem(&self.side),
        }
        // Re-inserting leaves the item's view shown (at its old place) though it is still marked
        // hidden: open and shut it again so AppKit hides the view.
        if collapsed {
            self.side.setCollapsed(false);
            self.side.setCollapsed(true);
        }
        self.split.splitView().layoutSubtreeIfNeeded();
    }

    /// The tab strip along the top of the page area (`on`), with the pinned tabs, space switcher
    /// and favourites when `extras` (the sidebar has them otherwise).
    fn place_strip(&self, on: bool, extras: bool) {
        let strip = self.sidebar.strip();
        if on && let Some(holder) = parent_of(&self.content) {
            strip.attach(&holder);
        } else if !on {
            strip.detach();
        }
        strip.set_extras(extras);
        self.controller.borrow_mut().set_tabs_on_strip(on);
        if let Some(c) = self.toolbar_top.borrow().as_ref() {
            c.setConstant(if on { strip_height() } else { 0.0 });
        }
    }

    /// The strip's height follows the tab density: sets it and the room the page leaves for it.
    pub(crate) fn refresh_strip_height(&self) {
        let strip = self.sidebar.strip();
        strip.refresh_height();
        if strip.is_shown()
            && let Some(c) = self.toolbar_top.borrow().as_ref()
        {
            c.setConstant(strip_height());
        }
        self.update_insets();
    }

    /// The address field and navigation buttons in a toolbar over the page (`on`), or in the
    /// sidebar's top row (off).
    fn place_toolbar(&self, on: bool) {
        let holder = parent_of(&self.content);
        let in_toolbar = parent_of(&self.toolbar).is_some();
        if on == in_toolbar {
            return;
        }
        let Some(holder) = holder else { return };
        if on {
            self.sidebar.move_top_out(&self.pill);
            self.toolbar.addArrangedSubview(&self.sidebar.top_row());
            self.toolbar.addArrangedSubview(&self.pill);
            holder.addSubview(&self.toolbar);
            let c = |a: Retained<objc2_app_kit::NSLayoutConstraint>| a.setActive(true);
            let top = self.toolbar.topAnchor().constraintEqualToAnchor_constant(
                &holder.topAnchor(),
                if self.sidebar.strip().is_shown() {
                    strip_height()
                } else {
                    0.0
                },
            );
            c(top.clone());
            *self.toolbar_top.borrow_mut() = Some(top);
            c(self
                .toolbar
                .leadingAnchor()
                .constraintEqualToAnchor(&holder.leadingAnchor()));
            c(self
                .toolbar
                .trailingAnchor()
                .constraintEqualToAnchor(&holder.trailingAnchor()));
            c(self
                .toolbar
                .heightAnchor()
                .constraintEqualToConstant(TOOLBAR_HEIGHT));
        } else {
            self.toolbar.removeFromSuperview();
            self.sidebar.move_top_in(&self.pill);
        }
    }

    /// Gives every hover box under `v` the width of its button plus 4 (once).
    fn fix_box_widths(v: &objc2_app_kit::NSView) {
        use objc2_app_kit::NSUserInterfaceItemIdentification as Id;
        let tag = objc2_foundation::ns_string!("chrome-fixed");
        if v.downcast_ref::<crate::features::sidebar::hover_box::HoverBox>()
            .is_some()
            && !Id::identifier(v).is_some_and(|i| &*i == tag)
            && let Some(inner) = v.subviews().firstObject()
        {
            Id::setIdentifier(v, Some(tag));
            let c = v
                .widthAnchor()
                .constraintEqualToAnchor_constant(&inner.widthAnchor(), 4.0);
            c.setPriority(760.0);
            c.setActive(true);
        }
        for s in v.subviews().iter() {
            Self::fix_box_widths(&s);
        }
    }

    /// Marks `v` and everything under it as needing layout again.
    fn relayout(v: &objc2_app_kit::NSView) {
        v.setNeedsUpdateConstraints(true);
        v.setNeedsLayout(true);
        for s in v.subviews().iter() {
            Self::relayout(&s);
        }
    }

    /// Chrome's second row (`chrome`, under the tab strip): back, forward and reload, the
    /// address field filling what is left, then the features' items, all in the one row, on
    /// the selected tab's tone so the tab joins it. Otherwise the toolbar as it was.
    fn arrange_toolbar(&self, chrome: bool) {
        use objc2_app_kit::{
            NSLayoutAttribute, NSLayoutConstraintOrientation, NSStackViewDistribution,
            NSStackViewGravity,
        };
        if parent_of(&self.toolbar).is_none() {
            return;
        }
        let top = self.sidebar.top_row();
        let in_top = parent_of(&self.pill)
            .is_some_and(|p| std::ptr::eq(&*p, &**top as &objc2_app_kit::NSView));
        let height = |v: &objc2_app_kit::NSView, h: f64| {
            for c in v.constraints().iter() {
                if c.firstAttribute() == NSLayoutAttribute::Height
                    && c.secondAttribute() == NSLayoutAttribute::NotAnAttribute
                {
                    c.setConstant(h);
                }
            }
        };
        if chrome != in_top {
            self.pill.removeFromSuperview();
            if chrome {
                // After back, forward and reload (the trailing gravity's first three).
                top.insertView_atIndex_inGravity(&self.pill, 3, NSStackViewGravity::Trailing);
                top.setCustomSpacing_afterView(6.0, &self.pill);
            } else {
                self.toolbar.addArrangedSubview(&self.pill);
            }
            let (distribution, hug) = if chrome {
                (NSStackViewDistribution::Fill, 1.0)
            } else {
                (NSStackViewDistribution::GravityAreas, 250.0)
            };
            top.setDistribution(distribution);
            self.toolbar.setDistribution(distribution);
            self.pill.setContentHuggingPriority_forOrientation(
                hug,
                NSLayoutConstraintOrientation::Horizontal,
            );
            height(&self.pill, if chrome { 30.0 } else { 34.0 });
        }
        if chrome {
            // Only the address field stretches; the buttons keep their size. (A box has no
            // natural width of its own, so hugging says nothing for it: its width follows its
            // button's, a little above the 750 pt minimum it has.)
            for v in top.arrangedSubviews().iter() {
                Self::fix_box_widths(&v);
            }
            for v in top.arrangedSubviews().iter() {
                if !std::ptr::eq(&*v, &*self.pill as &objc2_app_kit::NSView) {
                    v.setContentHuggingPriority_forOrientation(
                        750.0,
                        NSLayoutConstraintOrientation::Horizontal,
                    );
                }
            }
            // The stack builds its stretch constraints when the distribution is set, from the
            // priorities as they are then.
            for stack in [&top, &self.toolbar] {
                stack.setDistribution(NSStackViewDistribution::GravityAreas);
                stack.setDistribution(NSStackViewDistribution::Fill);
            }
        }
        height(
            &self.toolbar,
            if chrome {
                CHROME_TOOLBAR
            } else {
                TOOLBAR_HEIGHT
            },
        );
        Self::relayout(&self.toolbar);
        // The toolbar's own fill, behind everything in it.
        let mtm = objc2::MainThreadMarker::new().expect("main thread");
        let id = objc2_foundation::ns_string!("toolbar-fill");
        let have = self.toolbar.subviews().iter().find(|v| {
            objc2_app_kit::NSUserInterfaceItemIdentification::identifier(&**v)
                .is_some_and(|i| &*i == id)
        });
        match (chrome, have) {
            (true, None) => {
                let fill = look::rounded_box(
                    mtm,
                    &look::color(super::theme_look::Tone::Selected),
                    0.0,
                    NSSize::ZERO,
                );
                objc2_app_kit::NSUserInterfaceItemIdentification::setIdentifier(&*fill, Some(id));
                fill.setTranslatesAutoresizingMaskIntoConstraints(false);
                self.toolbar.addSubview_positioned_relativeTo(
                    &fill,
                    objc2_app_kit::NSWindowOrderingMode::Below,
                    None,
                );
                for (a, b) in [
                    (fill.leadingAnchor(), self.toolbar.leadingAnchor()),
                    (fill.trailingAnchor(), self.toolbar.trailingAnchor()),
                ] {
                    a.constraintEqualToAnchor(&b).setActive(true);
                }
                for (a, b) in [
                    (fill.topAnchor(), self.toolbar.topAnchor()),
                    (fill.bottomAnchor(), self.toolbar.bottomAnchor()),
                ] {
                    a.constraintEqualToAnchor(&b).setActive(true);
                }
            }
            (false, Some(v)) => v.removeFromSuperview(),
            _ => {}
        }
    }

    /// Insets of the page and the toolbar: the page's gap sits on the side away from the sidebar's
    /// divider, below the toolbar, and clear of the traffic lights wherever the sidebar is not.
    pub(crate) fn update_insets(&self) {
        let Some(holder) = parent_of(&self.content) else {
            return;
        };
        let gap = look::gap();
        let edge = self.sidebar_edge();
        let hidden = self.side.isCollapsed();
        // The traffic lights sit over the page when the sidebar is on the right or hidden.
        let lights_over_page = hidden || edge == Edge::Right;
        let toolbar = parent_of(&self.toolbar).is_some();
        let strip = self.sidebar.strip().is_shown();
        let top = if strip {
            strip_height() + CHROME_TOOLBAR
        } else if toolbar {
            TOOLBAR_HEIGHT
        } else if lights_over_page {
            LIGHTS_HEIGHT
        } else {
            gap
        };
        let b = holder.bounds();
        // The divider is the gap on the sidebar's side; the other side keeps its own gap.
        let x = if edge == Edge::Right && !hidden {
            gap
        } else {
            0.0
        };
        // A side panel (the assistant) is a column on the backdrop like the sidebar, on the side
        // away from it and flush with the window's edge; the gap sits between it and the page.
        use objc2_app_kit::NSUserInterfaceItemIdentification as _;
        let panel = holder
            .subviews()
            .iter()
            .find(|v| !v.isHidden() && v.identifier().is_some_and(|i| i.to_string() == SIDE_PANEL));
        // Never more than 45% of the room: the page keeps most of a narrow window.
        let pw = SIDE_PANEL_WIDTH
            .min(((b.size.width - gap) * 0.45).floor())
            .max(0.0);
        let panel_left = edge == Edge::Right && !hidden;
        let (x, w) = match (&panel, panel_left) {
            (None, _) => (x, b.size.width - gap),
            (Some(_), true) => (pw + gap, b.size.width - pw - gap),
            (Some(_), false) => (x, b.size.width - x - pw - gap),
        };
        self.content.setFrame(NSRect::new(
            NSPoint::new(x, gap),
            NSSize::new(w.max(0.0), (b.size.height - gap - top).max(0.0)),
        ));
        if let Some(p) = panel {
            // Below the toolbar, and clear of the traffic lights when they sit over it.
            let panel_top = if strip {
                strip_height() + CHROME_TOOLBAR
            } else if toolbar {
                TOOLBAR_HEIGHT
            } else if panel_left {
                LIGHTS_HEIGHT
            } else {
                0.0
            };
            let px = if panel_left { 0.0 } else { b.size.width - pw };
            p.setFrame(NSRect::new(
                NSPoint::new(px, 0.0),
                NSSize::new(pw, (b.size.height - panel_top).max(0.0)),
            ));
            p.setAutoresizingMask(
                objc2_app_kit::NSAutoresizingMaskOptions::ViewHeightSizable
                    | if panel_left {
                        objc2_app_kit::NSAutoresizingMaskOptions::ViewMaxXMargin
                    } else {
                        objc2_app_kit::NSAutoresizingMaskOptions::ViewMinXMargin
                    },
            );
        }
        // Everything that fills the page area (the shown page, its paper, cover and overlays)
        // follows it, whatever the autoresizing did on the way here.
        let fill = objc2_app_kit::NSAutoresizingMaskOptions::ViewWidthSizable
            | objc2_app_kit::NSAutoresizingMaskOptions::ViewHeightSizable;
        let area = self.content.bounds();
        for v in self.content.subviews().iter() {
            if v.autoresizingMask().contains(fill) && v.frame() != area {
                v.setFrame(area);
            }
        }
        // Wherever the traffic lights really are (not where one Mac put them): the toolbar's
        // controls start after the zoom button when it sits over the toolbar, else 8 pt in.
        let left = if toolbar && !strip {
            self.lights_inset_in(&self.toolbar).max(8.0)
        } else {
            8.0
        };
        let pad = if strip { 5.0 } else { 6.0 };
        self.toolbar.setEdgeInsets(objc2_foundation::NSEdgeInsets {
            top: pad,
            left,
            bottom: pad,
            right: 8.0,
        });
        if strip {
            let view = self.sidebar.strip().view();
            self.sidebar
                .strip()
                .set_lights_inset(self.lights_inset_in(&view));
        }
        self.update_lights_row();
    }

    /// Whether a swipe beginning at `point` (window coordinates) in the top bars is the space
    /// swipe's: over the tab strip while its tabs fit, or over the toolbar below it.
    pub(crate) fn swipe_in_top_bars(&self, point: NSPoint) -> bool {
        let strip = self.sidebar.strip();
        if !strip.is_shown() {
            return false;
        }
        let p = self.toolbar.convertPoint_fromView(point, None);
        let b = self.toolbar.bounds();
        strip.claims_swipe(point)
            || (!self.toolbar.isHiddenOrHasHiddenAncestor()
                && p.x >= 0.0
                && p.y >= 0.0
                && p.x < b.size.width
                && p.y < b.size.height)
    }

    /// The right edge of the three window buttons in `view`'s coordinates; `None` in full screen
    /// (the buttons are in the menu bar's strip then) or when the window has none.
    pub(crate) fn lights_edge_in(&self, view: &objc2_app_kit::NSView) -> Option<f64> {
        use objc2_app_kit::{NSWindowButton, NSWindowStyleMask};
        if self
            .window
            .styleMask()
            .contains(NSWindowStyleMask::FullScreen)
        {
            return None;
        }
        let spread = TEST_SPREAD.with(std::cell::Cell::get);
        [
            (NSWindowButton::CloseButton, 0.0),
            (NSWindowButton::MiniaturizeButton, 1.0),
            (NSWindowButton::ZoomButton, 2.0),
        ]
        .into_iter()
        .filter_map(|(kind, k)| self.window.standardWindowButton(kind).map(|b| (b, k)))
        .filter(|(button, _)| !button.isHidden())
        .map(|(button, k)| {
            let r = button.convertRect_toView(button.bounds(), Some(view));
            r.origin.x + r.size.width + spread * k
        })
        .reduce(f64::max)
    }

    /// How far in from `view`'s left edge its controls must start to clear the window buttons:
    /// 0 when the buttons are not over it (they end before its left edge).
    pub(crate) fn lights_inset_in(&self, view: &objc2_app_kit::NSView) -> f64 {
        self.lights_edge_in(view)
            .map_or(0.0, |edge| (edge + LIGHTS_GAP).max(0.0))
    }

    /// Keeps the sidebar's top row (back, forward, reload) clear of the window buttons when it
    /// is in the sidebar, and the sidebar wide enough for both.
    pub(crate) fn update_lights_row(&self) {
        let row = self.sidebar.top_row();
        let in_sidebar = parent_of(&self.toolbar).is_none();
        let inset = if in_sidebar {
            self.lights_inset_in(&row)
        } else {
            0.0
        };
        self.sidebar.set_lights_inset(inset);
        // The sidebar may be narrower than that allows, if the user set or dragged it so.
        let min = self.min_sidebar_width();
        if !self.applying_width.get() && !self.side.isCollapsed() && self.sidebar_draggable() {
            self.side.setMinimumThickness(min);
            if self.sidebar_width() < min - 0.5 {
                self.set_sidebar_width(min);
            }
        }
    }

    /// The narrowest the sidebar may be: [`SIDEBAR_MIN`], or wider when the window buttons and
    /// the top row's items would not fit side by side.
    pub(crate) fn min_sidebar_width(&self) -> f64 {
        if parent_of(&self.toolbar).is_some() {
            return SIDEBAR_MIN;
        }
        let row = self.sidebar.top_row();
        let need = self.lights_inset_in(&row) + NAV_MIN + SIDE_MARGINS;
        need.clamp(SIDEBAR_MIN, SIDEBAR_MAX)
    }

    /// Re-lays the window buttons' room out after something moved them: a resize, full screen
    /// (in or out), another display or scaling.
    pub(crate) fn watch_lights(&self) {
        use objc2_app_kit::{
            NSWindowDidBecomeMainNotification, NSWindowDidChangeBackingPropertiesNotification,
            NSWindowDidChangeScreenNotification, NSWindowDidEnterFullScreenNotification,
            NSWindowDidExitFullScreenNotification, NSWindowDidResizeNotification,
        };
        let me = self.id;
        let block = block2::RcBlock::new(
            move |_n: std::ptr::NonNull<objc2_foundation::NSNotification>| {
                let again = move || {
                    if let Some(b) = super::find(me) {
                        b.update_insets();
                    }
                };
                again();
                // The buttons settle a moment after a full-screen change or a screen change.
                crate::later(300, again);
            },
        );
        // SAFETY: immutable extern statics.
        let names = unsafe {
            [
                NSWindowDidResizeNotification,
                NSWindowDidEnterFullScreenNotification,
                NSWindowDidExitFullScreenNotification,
                NSWindowDidChangeScreenNotification,
                NSWindowDidChangeBackingPropertiesNotification,
                // At launch nothing resizes, and the first measure can come before the buttons
                // are placed (the room came out 0 and Back sat under them).
                NSWindowDidBecomeMainNotification,
            ]
        };
        for name in names {
            // SAFETY: the block is retained by the centre until the `DragObserver` (dropped with
            // this window) removes the observer.
            let observer = unsafe {
                objc2_foundation::NSNotificationCenter::defaultCenter()
                    .addObserverForName_object_queue_usingBlock(
                        Some(name),
                        Some(&self.window),
                        None,
                        &block,
                    )
            };
            self.top_row_observers
                .borrow_mut()
                .push(DragObserver::new(observer));
        }
        // Measure again once the window is up (test windows never become main).
        for ms in [0, 300] {
            crate::later(ms, move || {
                if let Some(b) = super::find(me) {
                    b.update_insets();
                }
            });
        }
    }

    /// The sidebar's width in points right now.
    pub(crate) fn sidebar_width(&self) -> f64 {
        parent_of(&self.sidebar.view()).map_or(0.0, |v| v.frame().size.width)
    }

    /// Sets the sidebar to exactly `width` (clamped): pins the item's thickness for one layout,
    /// then frees it again so dragging still works.
    pub(crate) fn set_sidebar_width(&self, width: f64) {
        let width = if crate::features::sidebar::slim() {
            onyx_core::layout::SIDEBAR_SLIM
        } else {
            clamp_width(width).max(self.min_sidebar_width()).round()
        };
        self.width_wanted.set(width);
        if !self.side.isCollapsed() {
            self.pin_width(width);
        }
    }

    /// `layout.sidebar_draggable`.
    pub(crate) fn sidebar_draggable(&self) -> bool {
        // The slim sidebar has one width.
        !crate::features::sidebar::slim()
            && self
                .cx
                .settings
                .borrow()
                .value_json("layout.sidebar_draggable")
                .and_then(|v| v.as_bool())
                .unwrap_or(true)
    }

    /// The sidebar just went from shown to hidden: when the user dragged it shut, say so, as Zen
    /// does, so a vanished sidebar is not a surprise (Cmd-S brings it back).
    pub(crate) fn note_collapse(&self, by_drag: bool) {
        let now = self.side.isCollapsed();
        let was = self.was_collapsed.replace(now);
        if by_drag && now && !was {
            self.toast("Sidebar hidden. Press Cmd-Ctrl-S to show it.");
        }
    }

    fn pin_width(&self, width: f64) {
        self.applying_width.set(true);
        self.side.setMinimumThickness(width);
        self.side.setMaximumThickness(width);
        let split = self.split.splitView();
        split.layoutSubtreeIfNeeded();
        // The divider sits at the sidebar's width from the left, or that far from the right.
        let total = split.frame().size.width;
        let at = match self.sidebar_edge() {
            Edge::Left => width,
            Edge::Right => total - width - split.dividerThickness(),
        };
        split.setPosition_ofDividerAtIndex(at, 0);
        split.layoutSubtreeIfNeeded();
        // `layout.sidebar_draggable` off: the divider cannot move, so the width stays as set.
        if self.sidebar_draggable() {
            self.side.setMinimumThickness(self.min_sidebar_width());
            self.side.setMaximumThickness(SIDEBAR_MAX);
        }
        self.applying_width.set(false);
    }

    /// Hears the split view's resizes, so a dragged sidebar's width is saved.
    pub(crate) fn watch_sidebar_drag(&self) {
        let me = self.id;
        let block = block2::RcBlock::new(
            move |_n: std::ptr::NonNull<objc2_foundation::NSNotification>| {
                if let Some(b) = super::find(me) {
                    b.sidebar_resized();
                }
            },
        );
        let split = self.split.splitView();
        // SAFETY: the name is an immutable extern static; the block is retained by the centre
        // until `DragObserver` removes the observer.
        unsafe {
            let observer = objc2_foundation::NSNotificationCenter::defaultCenter()
                .addObserverForName_object_queue_usingBlock(
                    Some(objc2_app_kit::NSSplitViewDidResizeSubviewsNotification),
                    Some(&split),
                    None,
                    &block,
                );
            *self.drag_observer.borrow_mut() = Some(DragObserver(observer));
        }
    }

    /// Keeps "More" in step with the top row: its width changes with the sidebar's, and each
    /// item's with what the feature shows in it.
    pub(crate) fn watch_top_row(&self) {
        crate::features::sidebar::Sidebar::watch_collapsed_items();
        let me = self.id;
        let block = block2::RcBlock::new(
            move |_n: std::ptr::NonNull<objc2_foundation::NSNotification>| {
                // Not inside AppKit's layout pass: hiding a stack view's item there throws.
                crate::later(0, move || {
                    if let Some(b) = super::find(me) {
                        b.sidebar.refresh_overflow();
                    }
                });
            },
        );
        let row = self.sidebar.top_row();
        row.setPostsFrameChangedNotifications(true);
        let mut watched: Vec<Retained<objc2_app_kit::NSView>> = vec![Retained::into_super(row)];
        watched.extend(
            self.sidebar
                .nav_wrappers()
                .into_iter()
                .map(Retained::into_super),
        );
        for view in watched {
            // SAFETY: the name is an immutable extern static; the block is retained by the centre
            // until the `DragObserver` (dropped with this window) removes the observer.
            unsafe {
                let observer = objc2_foundation::NSNotificationCenter::defaultCenter()
                    .addObserverForName_object_queue_usingBlock(
                        Some(objc2_app_kit::NSViewFrameDidChangeNotification),
                        Some(&view),
                        None,
                        &block,
                    );
                self.top_row_observers
                    .borrow_mut()
                    .push(DragObserver(observer));
            }
        }
        self.sidebar.refresh_overflow();
    }

    /// The sidebar was dragged (not by us): save its width, once the drag has settled.
    pub(crate) fn sidebar_resized(&self) {
        // The split view's own width changing is the window being resized (its edge is dragged
        // with the button down too), never the divider.
        let total = self.split.splitView().frame().size.width;
        self.note_collapse(objc2_app_kit::NSEvent::pressedMouseButtons() & 1 != 0);
        // The sidebar moved (shown, hidden, dragged): the page's and toolbar's room for the
        // window buttons follows it.
        if !self.applying_width.get() {
            self.update_insets();
        }
        let window_resized = (self.split_width.replace(total) - total).abs() >= 0.5;
        if window_resized || self.applying_width.get() || self.side.isCollapsed() {
            return;
        }
        let width = self.sidebar_width().round();
        if (width - self.width_wanted.get()).abs() < 1.0 {
            return;
        }
        // Only a real drag saves: the button is down (our own layout moves leave it up).
        if objc2_app_kit::NSEvent::pressedMouseButtons() & 1 == 0 {
            return;
        }
        self.width_wanted.set(width);
        let generation = self.width_saved.get() + 1;
        self.width_saved.set(generation);
        let me = self.id;
        let when = dispatch2::DispatchTime::try_from(std::time::Duration::from_millis(400))
            .unwrap_or(dispatch2::DispatchTime::NOW);
        let _ = dispatch2::DispatchQueue::main().after(when, move || {
            let Some(b) = super::find(me) else { return };
            if b.width_saved.get() != generation || !super::persists(b.kind) {
                return;
            }
            let w = clamp_width(b.sidebar_width()).round();
            crate::features::settings_ui::set(&b.cx, "layout.sidebar_width", (w as u64).into());
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> Registry {
        let mut r = Registry::default();
        onyx_settings::unowned::register_unowned(&mut r);
        r
    }

    #[test]
    fn unset_layout_is_the_default_width_on_the_left() {
        let l = read(&registry());
        assert_eq!(
            clamp_width(l.sidebar_width),
            onyx_core::layout::SIDEBAR_DEFAULT
        );
        assert!(!l.sidebar_right);
        assert_eq!(l.mode, LayoutMode::OnlySidebar);
    }

    #[test]
    fn saved_layout_is_read_back() {
        let mut r = registry();
        r.set_json("layout.sidebar_width", 320.into()).unwrap();
        r.set_json("layout.sidebar_right", true.into()).unwrap();
        r.set_json("layout.mode", "collapsed_sidebar".into())
            .unwrap();
        let l = read(&r);
        assert_eq!(l.sidebar_width, 320.0);
        assert!(l.sidebar_right);
        assert_eq!(l.mode, LayoutMode::CollapsedSidebar);
        let p = plan(&l, false);
        assert!(!p.sidebar_visible && p.sidebar_edge == Edge::Right && p.sidebar_width == 320.0);
    }
}
