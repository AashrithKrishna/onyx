//! The Library's Downloads section: the list from `features/downloads`, grouped by day, with a
//! search, "Clear all" and the empty state.

use std::cell::RefCell;
use onyx_core::fonts::{Text, Weight};

use objc2::rc::Retained;
use objc2::sel;
use objc2_app_kit::{NSAccessibility, NSButton, NSSearchField, NSStackView, NSView};
use objc2_foundation::NSString;

use super::history::{now, utc_offset};
use super::style::{self};
use super::target::Target;
use super::text::day_title;
use crate::context::AppContext;
use crate::features::boosts::fn_target::FnTarget;
use crate::features::downloads::library_body;

struct Body {
    list: Retained<NSStackView>,
    empty: Retained<NSView>,
    search: Retained<NSSearchField>,
    /// Serves the rows (rebuilt on every change).
    rows: Retained<FnTarget>,
    /// Serves the search field and "Clear all", built once.
    _controls: Retained<FnTarget>,
}

thread_local! {
    /// One per window's Library: a change redraws every one.
    static BODIES: RefCell<Vec<Body>> = const { RefCell::new(Vec::new()) };
}

pub fn body(cx: &AppContext, library: &Target) -> Retained<NSView> {
    let mtm = cx.mtm;
    let target = FnTarget::new(mtm);
    let search = NSSearchField::new(mtm);
    search.setPlaceholderString(Some(&NSString::from_str("Search downloads")));
    search.setAccessibilityLabel(Some(&NSString::from_str("Search downloads")));
    target.bind(&search, |_| reload());
    // SAFETY: a plain push button; the target is bound below.
    let clear = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str("Clear all"), None, None, mtm) };
    clear.setAccessibilityLabel(Some(&NSString::from_str("Clear all downloads")));
    target.bind(&clear, |_| {
        if let Some(cx) = crate::context::context() {
            library_body::confirm_clear_all(&cx);
        }
    });
    // SAFETY: a plain push button; the target is bound below.
    let tidy = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str("Tidy downloads\u{2026}"), None, None, mtm) };
    tidy.setAccessibilityLabel(Some(&NSString::from_str("Tidy downloads")));
    target.bind(&tidy, |_| {
        if let Some(cx) = crate::context::context() {
            crate::features::downloads::tidy::run(&cx);
        }
    });
    let bar = style::hstack(mtm, 8.0);
    bar.addArrangedSubview(&search);
    bar.addArrangedSubview(&tidy);
    bar.addArrangedSubview(&clear);
    let list = style::vstack(mtm, 8.0);
    let scroll = crate::features::sidebar::PlainScroll::new(mtm);
    scroll.setDrawsBackground(false);
    scroll.setHasVerticalScroller(true);
    // The list is pinned to the scroll view's width; a bare document view drew zero wide.
    style::list_in_scroll(mtm, &scroll, &list);
    let column = style::vstack(mtm, 12.0);
    column.addArrangedSubview(&bar);
    column.addArrangedSubview(&scroll);
    let view = NSView::new(mtm);
    view.addSubview(&column);
    style::pin(&column, &view, 24.0);
    // The empty state keeps its text and its button.
    let folder = {
        let t: &objc2::runtime::AnyObject = library;
        // SAFETY: `Target` implements `showDownloads:` and lives as long as the Library.
        unsafe {
            NSButton::buttonWithTitle_target_action(
                &NSString::from_str("Show downloads folder"),
                Some(t),
                Some(sel!(showDownloads:)),
                mtm,
            )
        }
    };
    let empty = style::empty_state(
        mtm,
        "arrow.down.circle",
        "No downloads yet",
        "Downloads show up here.",
        (&cx.typography.font(Text::Title, Weight::Bold), &cx.typography.font(Text::Body, Weight::Regular)),
        Some(&folder),
    );
    empty.setHidden(true);
    view.addSubview(&empty);
    style::pin(&empty, &view, 0.0);
    BODIES.with(|b| {
        b.borrow_mut().push(Body {
            list,
            empty,
            search,
            rows: FnTarget::new(mtm),
            _controls: target,
        });
    });
    reload();
    view
}

/// Drops the closed window's body, so nothing keeps drawing into its dead views.
pub fn forget(window: &objc2_app_kit::NSWindow) {
    BODIES.with(|b| {
        b.borrow_mut()
            .retain(|body| !body.list.window().is_some_and(|w| std::ptr::eq(&*w, window)));
    });
}

pub fn reload() {
    let Some(cx) = crate::context::context() else {
        return;
    };
    BODIES.with(|b| {
        for body in b.borrow().iter() {
            body.rows.reset();
            let off = utc_offset();
            let today = now();
            let any = library_body::fill(
                &cx,
                &body.list,
                &body.rows,
                &body.search.stringValue().to_string(),
                &|day| day_title(day, today, off),
                off,
            );
            body.empty.setHidden(any);
        }
    });
}
