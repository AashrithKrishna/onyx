//! Sidebar toggles from Settings > Layout: the "New tab" row, the "Clear" button and a
//! floating "scroll to the selected tab" button.

use objc2::{DefinedClass, MainThreadOnly, sel};
use objc2_app_kit::NSAccessibility as _;
use objc2_app_kit::{NSAutoresizingMaskOptions, NSButton, NSScrollView};
use objc2_foundation::{NSPoint, NSRect, NSSize, ns_string};

use super::{CLEAR, NEW_TAB, PINNED, Source, TABS, TABS_LABEL, symbol};

/// A Layout switch (all default on).
pub(super) fn shown(key: &str) -> bool {
    crate::context::context().is_none_or(|cx| {
        cx.settings
            .borrow()
            .value_json(key)
            .and_then(|v| v.as_bool())
            .unwrap_or(true)
    })
}

/// The outline's top-level rows, in order: "New tab" only while its switch is on.
/// With the loose tabs on the tab strip (`listed` off) only the pinned section stays.
pub(super) fn top_rows(new_tab: bool, listed: bool) -> Vec<&'static str> {
    // `layout.new_tab_position` = bottom: the button follows the tab list instead of heading it.
    let bottom = crate::context::context().is_some_and(|cx| {
        cx.settings
            .borrow()
            .value_json("layout.new_tab_position")
            .and_then(|v| v.as_str().map(str::to_owned))
            .as_deref()
            == Some("bottom")
    });
    let rows = if bottom {
        [PINNED, CLEAR, TABS_LABEL, TABS, NEW_TAB]
    } else {
        [PINNED, CLEAR, TABS_LABEL, NEW_TAB, TABS]
    };
    rows.into_iter()
        .filter(|k| (new_tab || *k != NEW_TAB) && (listed || *k == PINNED))
        .collect()
}

const SIZE: f64 = 26.0;

impl Source {
    /// The round button over the tab list's bottom corner; hidden until the selected tab is
    /// out of view.
    pub(super) fn make_scroll_button(&self, scroll: &NSScrollView) {
        let mtm = self.mtm();
        let target: &objc2::runtime::AnyObject = self;
        // SAFETY: `Source` implements `scrollToSelected:` and lives as long as the sidebar.
        let b = unsafe {
            NSButton::buttonWithTitle_target_action(
                ns_string!(""),
                Some(target),
                Some(sel!(scrollToSelected:)),
                mtm,
            )
        };
        b.setBordered(false);
        b.setImage(Some(&symbol("arrow.down.to.line")));
        b.setContentTintColor(Some(&super::color(super::Tone::Ink2)));
        b.setAccessibilityLabel(Some(ns_string!("Scroll to selected tab")));
        b.setToolTip(Some(ns_string!("Scroll to the selected tab")));
        b.setWantsLayer(true);
        b.setFrame(NSRect::new(NSPoint::new(0.0, 8.0), NSSize::new(SIZE, SIZE)));
        b.setAutoresizingMask(NSAutoresizingMaskOptions::ViewMinXMargin);
        b.setHidden(true);
        scroll.addSubview(&b);
        *self.ivars().scroll_button.borrow_mut() = Some(b);
        // Re-check whenever the list scrolls.
        let clip = scroll.contentView();
        clip.setPostsBoundsChangedNotifications(true);
        let weak = objc2::rc::Weak::from_retained(&objc2::Message::retain(self));
        let block = block2::RcBlock::new(
            move |_n: std::ptr::NonNull<objc2_foundation::NSNotification>| {
                if let Some(s) = weak.load() {
                    s.update_scroll_button();
                }
            },
        );
        // SAFETY: an immutable extern static; the block is retained by the centre until the
        // observer is removed with the window's `DragObserver`s.
        let o = unsafe {
            objc2_foundation::NSNotificationCenter::defaultCenter()
                .addObserverForName_object_queue_usingBlock(
                    Some(objc2_app_kit::NSViewBoundsDidChangeNotification),
                    Some(&clip),
                    None,
                    &block,
                )
        };
        self.ivars()
            .observers
            .borrow_mut()
            .push(crate::features::window::layout::DragObserver::new(o));
    }

    /// The selected tab's row, if it has one.
    fn selected_row(&self) -> Option<isize> {
        let outline = self.ivars().outline.borrow().clone()?;
        let id = self.ivars().controller.borrow().selected()?;
        let key = self.key(&id.to_string());
        // SAFETY: an item this data source returned.
        let row = unsafe { outline.rowForItem(Some(&key)) };
        (row >= 0).then_some(row)
    }

    /// Whether the scroll button should show now: switch on, and the selected row off screen.
    pub(super) fn scroll_button_wanted(&self) -> bool {
        if !shown("layout.show_scroll_to_selected_button") {
            return false;
        }
        let (Some(outline), Some(row)) =
            (self.ivars().outline.borrow().clone(), self.selected_row())
        else {
            return false;
        };
        let rows = outline.rowsInRect(outline.visibleRect());
        let row = row as usize;
        !(row >= rows.location && row < rows.location + rows.length)
    }

    pub(super) fn update_scroll_button(&self) {
        let want = self.scroll_button_wanted();
        if let Some(b) = self.ivars().scroll_button.borrow().as_ref() {
            // SAFETY: a property getter on the main thread.
            if let Some(scroll) = unsafe { b.superview() } {
                let w = scroll.bounds().size.width;
                b.setFrameOrigin(NSPoint::new(w - SIZE - 6.0, 8.0));
            }
            b.setHidden(!want);
        }
    }

    pub(super) fn scroll_to_selected(&self) {
        if let (Some(outline), Some(row)) =
            (self.ivars().outline.borrow().clone(), self.selected_row())
        {
            outline.scrollRowToVisible(row);
        }
        self.update_scroll_button();
    }
}

impl super::Sidebar {
    /// Test hooks: whether the scroll button is hidden, whether it should show, and a press.
    pub(crate) fn scroll_button_hidden(&self) -> Option<bool> {
        self.source
            .ivars()
            .scroll_button
            .borrow()
            .as_ref()
            .map(|b| b.isHidden())
    }
    pub(crate) fn scroll_button_is_wanted(&self) -> bool {
        self.source.scroll_button_wanted()
    }
    pub(crate) fn press_scroll_button(&self) {
        self.source.scroll_to_selected();
    }
    pub(crate) fn outline_view(&self) -> Option<objc2::rc::Retained<objc2_app_kit::NSOutlineView>> {
        self.source.ivars().outline.borrow().clone()
    }
    pub(crate) fn refresh_scroll_button(&self) {
        self.source.update_scroll_button();
    }
    /// Test hook: the cell drawn for tab `id`'s row.
    pub(crate) fn row_cell(
        &self,
        id: uuid::Uuid,
    ) -> Option<objc2::rc::Retained<objc2_app_kit::NSView>> {
        let outline = self.outline_view()?;
        let key = self.source.key(&id.to_string());
        // SAFETY: an item this data source returned.
        let row = unsafe { outline.rowForItem(Some(&key)) };
        if row < 0 {
            return None;
        }
        outline.viewAtColumn_row_makeIfNecessary(0, row, true)
    }
    /// Whether the divider row shows its "Clear" button.
    pub(crate) fn clear_button_present(&self) -> bool {
        self.source
            .ivars()
            .outline
            .borrow()
            .as_ref()
            .inspect(|o| o.layoutSubtreeIfNeeded());
        self.source.ivars().clear_button.borrow().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_tab_row_leaves_when_its_switch_is_off() {
        assert_eq!(top_rows(true, true).len(), 5);
        assert!(!top_rows(false, true).contains(&NEW_TAB));
        assert_eq!(top_rows(false, true)[0], PINNED);
    }
}
