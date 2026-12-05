//! Split view in the window: up to 4 panes from the selected tab's group, draggable handles,
//! focus, Option-click on a sidebar row, the split shortcuts, and the sleeper's visible flag.

mod container;
mod handle;

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType, NSView};
use objc2_quartz_core::CATransaction;
use onyx_browser::Event;
use onyx_browser::split::{SplitKeys, Splits};
use onyx_core::model::SidebarSection;
use onyx_core::shortcuts::Action;
use onyx_core::split::{GridType, Rect, Side, SplitError, SplitGroup};
use onyx_settings::Registry as Settings;
use url::Url;
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::MenuItem;
use crate::features::window::{find, for_context, look};
use container::{Container, Pane, ns_rect};
use handle::HandleView;

pub(crate) const FULL: &str = "A split holds up to 4 pages.";

thread_local! {
    static KEYS: OnceCell<SplitKeys> = const { OnceCell::new() };
    /// Each window's container, panes and handles, by `Browser::id`.
    static VIEWS: RefCell<HashMap<u64, Views>> = RefCell::default();
}

struct Views {
    container: Retained<Container>,
    panes: Vec<Retained<Pane>>,
    handles: Vec<Retained<HandleView>>,
}

pub(crate) fn register_settings(settings: &mut Settings) {
    let keys = onyx_browser::split::register(settings);
    KEYS.with(|k| {
        let _ = k.set(keys);
    });
}

fn setting(cx: &AppContext, f: impl Fn(&SplitKeys) -> &onyx_settings::Key<bool>) -> bool {
    KEYS.with(|k| k.get().is_none_or(|k| cx.settings.borrow().get(f(k))))
}

/// The selected tab's group in `cx`'s window.
fn current_group(cx: &AppContext) -> Option<SplitGroup> {
    let c = cx.controller.borrow();
    c.device().group_of(c.selected()?).cloned()
}

/// Whether the page area shows a split.
pub fn is_split(cx: &AppContext) -> bool {
    current_group(cx).is_some()
}

/// How many panes the shown split has (0 when none).
pub fn group_len(cx: &AppContext) -> usize {
    current_group(cx).map_or(0, |g| g.tabs().len())
}

pub(crate) fn page_content(cx: &AppContext, tab: Uuid) -> Option<Retained<NSView>> {
    let b = for_context(cx)?;
    cx.controller.borrow().device().group_of(tab)?;
    let container = VIEWS.with(|v| {
        v.borrow_mut()
            .entry(b.id)
            .or_insert_with(|| Views {
                container: Container::new(cx.mtm, b.id),
                panes: Vec::new(),
                handles: Vec::new(),
            })
            .container
            .clone()
    });
    // The page area sizes the container next; lay out with the size it will have.
    container.setFrame(b.content.bounds());
    relayout(b.id);
    Some(Retained::into_super(container))
}

/// Lays out window `window`'s panes and handles for its selected tab's group.
pub(crate) fn relayout(window: u64) {
    let Some(b) = find(window) else {
        // The window closed.
        VIEWS.with(|v| v.borrow_mut().remove(&window));
        return;
    };
    let (group, focused) = {
        let c = b.controller.borrow();
        let sel = c.selected();
        (sel.and_then(|s| c.device().group_of(s).cloned()), sel)
    };
    let Some(group) = group else {
        b.pages.borrow_mut().set_visible_split(Vec::new());
        return;
    };
    let tabs = group.tabs();
    b.pages.borrow_mut().set_visible_split(tabs.clone());
    // Pages first: making one runs other features' hooks, so no view state is borrowed.
    // A sleeping tab that is not focused stays asleep behind a stand-in until it is clicked;
    // a page made now is covered until it first paints.
    let awake: Vec<bool> = tabs.iter().map(|&t| b.is_awake(t)).collect();
    let pages: Vec<_> = tabs
        .iter()
        .zip(&awake)
        .map(|(&t, &up)| (up || Some(t) == focused).then(|| b.page_for(t)))
        .collect();
    let Some(mut views) = VIEWS.with(|v| v.borrow_mut().remove(&window)) else {
        return;
    };
    let bounds = views.container.bounds();
    let layout = group.frames(
        Rect::new(0.0, 0.0, bounds.size.width, bounds.size.height),
        look::GAP,
    );
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    views.panes.retain(|p| {
        let keep = tabs.contains(&p.tab());
        if !keep {
            p.removeFromSuperview();
        }
        keep
    });
    let n = tabs.len();
    for (i, ((tab, rect), page)) in layout.panes.iter().zip(&pages).enumerate() {
        let pane = match views.panes.iter().find(|p| p.tab() == *tab) {
            Some(p) => p.clone(),
            None => {
                let p = Pane::new(b.cx.mtm, window, *tab);
                views.panes.push(p.clone());
                p
            }
        };
        // SAFETY: a getter on the main thread.
        if unsafe { pane.superview() }.is_none() {
            views.container.addSubview(&pane);
        }
        if let Some(page) = page {
            pane.hold(&page.ns_view());
        }
        if page.is_none() || !awake[i] {
            if !pane.has_cover()
                && let Some(image) = stand_in(&b, *tab, rect.w, rect.h)
            {
                pane.show_cover(b.cx.mtm, &image);
            }
        } else if page.is_some() {
            pane.hide_cover();
        }
        let title = b
            .pages
            .borrow()
            .page_info(*tab)
            .map(|(_, t)| t)
            .unwrap_or_default();
        let label = format!("Page {} of {n}, {title}", i + 1);
        pane.place(ns_rect(*rect), Some(*tab) == focused, label.trim_end_matches(", "));
    }
    let group_id = group.id;
    while views.handles.len() > layout.handles.len() {
        if let Some(h) = views.handles.pop() {
            h.removeFromSuperview();
        }
    }
    for (i, h) in layout.handles.iter().enumerate() {
        let frame = ns_rect(h.rect);
        match views.handles.get(i) {
            Some(view) => view.update(group_id, h.clone(), frame),
            None => {
                let view = HandleView::new(
                    b.cx.mtm,
                    group_id,
                    h.clone(),
                    Box::new(move |g, path, index, delta| resize(window, g, path, index, delta)),
                );
                view.setFrame(frame);
                views.container.addSubview(&view);
                views.handles.push(view);
            }
        }
    }
    CATransaction::commit();
    VIEWS.with(|v| v.borrow_mut().insert(window, views));
}

fn resize(window: u64, group: Uuid, path: &[usize], index: usize, delta: f64) {
    let Some(b) = find(window) else {
        return;
    };
    Splits::resize(&mut b.controller.borrow_mut(), group, path, index, delta);
    relayout(window);
}

/// The pane's "Remove from split" button.
pub(crate) fn remove_tab(window: u64, tab: Uuid) {
    if let Some(b) = find(window) {
        Splits::remove(&mut b.controller.borrow_mut(), tab);
    }
}

pub(crate) fn sidebar_row_badge(cx: &AppContext, tab: Uuid) -> Option<(&'static str, String)> {
    cx.controller
        .borrow()
        .device()
        .group_of(tab)
        .map(|_| ("rectangle.split.2x1", ", in split view".to_string()))
}

/// Only Option, ignoring Caps Lock, Fn and the device bits.
fn only_option(m: NSEventModifierFlags) -> bool {
    let keys = NSEventModifierFlags::Command
        | NSEventModifierFlags::Option
        | NSEventModifierFlags::Control
        | NSEventModifierFlags::Shift;
    (m & keys) == NSEventModifierFlags::Option
}

/// Option-click on a sidebar row splits that tab with the current one.
pub(crate) fn on_sidebar_click(cx: &AppContext, tab: Uuid, m: NSEventModifierFlags) -> bool {
    if !only_option(m) || !setting(cx, |k| &k.tab_click) {
        return false;
    }
    let current = cx.controller.borrow().selected();
    if current.is_none_or(|c| c == tab) {
        return false;
    }
    let result = Splits::split_with_current(&mut cx.controller.borrow_mut(), tab, Side::Right);
    report(cx, result.map(|_| ()));
    true
}

fn report(cx: &AppContext, result: Result<(), SplitError>) {
    match result {
        Err(SplitError::Full) => {
            if let Some(b) = for_context(cx) {
                b.toast(FULL);
            }
        }
        Err(e) => eprintln!("onyx: couldn't split: {e:?}"),
        Ok(()) => {}
    }
}

/// A mouse-down in a pane focuses its tab. Never swallowed.
pub(crate) fn on_event(cx: &AppContext, event: &NSEvent) -> bool {
    if event.r#type() != NSEventType::LeftMouseDown
        || event.window(cx.mtm).is_none_or(|w| !std::ptr::eq(&*w, &*cx.window))
    {
        return false;
    }
    let Some(b) = for_context(cx) else {
        return false;
    };
    let hit = VIEWS.with(|v| {
        let v = v.borrow();
        let views = v.get(&b.id)?;
        views.container.window()?;
        views.panes.iter().find_map(|p| {
            let point = p.convertPoint_fromView(event.locationInWindow(), None);
            p.mouse_inRect(point, p.bounds()).then(|| p.tab())
        })
    });
    if let Some(tab) = hit
        && cx.controller.borrow().selected() != Some(tab)
    {
        let _ = cx.controller.borrow_mut().select(tab);
    }
    false
}

/// A tab moved to another space leaves its group: a group whose tabs sit in different spaces
/// keeps the tabs in its first tab's space.
fn drop_moved_tabs(cx: &AppContext) {
    let stray: Vec<Uuid> = {
        let c = cx.controller.borrow();
        let tree = c.tree();
        c.device()
            .splits
            .iter()
            .flatten()
            .flat_map(|g| {
                let tabs = g.tabs();
                let home = tree.space_id_of(tabs[0]);
                tabs.into_iter()
                    .filter(move |&t| tree.space_id_of(t) != home)
                    .collect::<Vec<_>>()
            })
            .collect()
    };
    for tab in stray {
        let space = cx.controller.borrow().tree().space_id_of(tab);
        if let Some(space) = space {
            Splits::on_tab_moved_to_space(&mut cx.controller.borrow_mut(), tab, space);
        }
    }
}

pub(crate) fn on_controller_event(cx: &AppContext, event: &Event) {
    if !matches!(event, Event::TreeChanged | Event::SelectionChanged(_)) {
        return;
    }
    if matches!(event, Event::TreeChanged) {
        drop_moved_tabs(cx);
    }
    let Some(b) = for_context(cx) else {
        return;
    };
    // After the window has handled the event (it shows the new selection first).
    let id = b.id;
    DispatchQueue::main().exec_async(move || {
        if let Some(b) = find(id) {
            b.refresh_content();
            relayout(id);
        }
    });
}

pub(crate) fn menu_items() -> Vec<MenuItem> {
    [
        ("Grid split", Action::SplitGrid, "split.grid"),
        ("Vertical split", Action::SplitVertical, "split.vertical"),
        ("Horizontal split", Action::SplitHorizontal, "split.horizontal"),
        ("Unsplit", Action::Unsplit, "split.unsplit"),
        ("New empty split", Action::NewEmptySplit, "split.new_empty"),
    ]
    .into_iter()
    .map(|(title, action, id)| {
        let (key, modifiers) = super::menu_key(action);
        MenuItem {
            menu: "View",
            title: title.to_string(),
            key,
            modifiers,
            action: id,
        }
    })
    .collect()
}

/// The most recently selected other tab in the current space.
fn recent_other(cx: &AppContext, except: Uuid) -> Option<Uuid> {
    let c = cx.controller.borrow();
    let space = c.current_space();
    let tree = c.tree();
    c.device()
        .last_active
        .as_ref()?
        .iter()
        .filter(|&(&id, _)| {
            id != except
                && tree.item(id).is_some_and(|i| !i.is_folder())
                && tree.space_id_of(id) == Some(space)
        })
        .max_by(|a, b| a.1.total_cmp(b.1))
        .map(|(&id, _)| id)
}

fn split_as(cx: &AppContext, grid: GridType) {
    let Some(sel) = cx.controller.borrow().selected() else {
        return;
    };
    if let Some(g) = current_group(cx) {
        Splits::set_grid(&mut cx.controller.borrow_mut(), g.id, grid);
        return;
    }
    let Some(other) = recent_other(cx, sel) else {
        return;
    };
    let result = Splits::split(&mut cx.controller.borrow_mut(), &[sel, other], grid);
    report(cx, result.map(|_| ()));
}

fn new_empty_split(cx: &AppContext) {
    let Some(sel) = cx.controller.borrow().selected() else {
        return;
    };
    if group_len(cx) >= onyx_core::split::MAX_PANES {
        return report(cx, Err(SplitError::Full));
    }
    let blank = Url::parse("about:blank").expect("valid URL");
    if cx
        .controller
        .borrow_mut()
        .new_tab(blank, "", SidebarSection::Tabs)
        .is_err()
    {
        return;
    }
    let Some(new) = cx.controller.borrow().selected() else {
        return;
    };
    let _ = cx.controller.borrow_mut().select(sel);
    let result = Splits::split_with_current(&mut cx.controller.borrow_mut(), new, Side::Right);
    let _ = cx.controller.borrow_mut().select(new);
    report(cx, result.map(|_| ()));
    DispatchQueue::main().exec_async(crate::features::command_bar::open_bar);
}

pub(crate) fn on_action(cx: &AppContext, action: &str) -> bool {
    match action {
        "split.grid" => split_as(cx, GridType::Grid),
        "split.vertical" | "new-split-view" => split_as(cx, GridType::Vertical),
        "split.horizontal" => split_as(cx, GridType::Horizontal),
        "split.unsplit" | "unsplit-view" => {
            if let Some(g) = current_group(cx) {
                Splits::unsplit(&mut cx.controller.borrow_mut(), g.id);
            }
        }
        "split.new_empty" => new_empty_split(cx),
        _ => return false,
    }
    true
}

/// Opens `url` as a new tab next to `opener` and splits it with the tab shown (Option-click,
/// "Open link in split view").
pub(crate) fn open_in_split(cx: &AppContext, url: Url, opener: Uuid) {
    let opened = cx.controller.borrow_mut().open_from_link(opener, url);
    let Ok(new) = opened else {
        return;
    };
    // `open_from_link` leaves the selection on the opener.
    let result = Splits::split_with_current(&mut cx.controller.borrow_mut(), new, Side::Right);
    report(cx, result.map(|_| ()));
}

/// Makes a group of the shown tab and `tab` (Peek's Split button).
pub(crate) fn split_with(cx: &AppContext, tab: Uuid) {
    let result = Splits::split_with_current(&mut cx.controller.borrow_mut(), tab, Side::Right);
    report(cx, result.map(|_| ()));
}

/// Takes `tab` out of its split (the sidebar row menu's "Remove from split").
pub(crate) fn remove_from_split(cx: &AppContext, tab: Uuid) {
    Splits::remove(&mut cx.controller.borrow_mut(), tab);
}

/// Clicking a sleeping pane's stand-in focuses its tab, which wakes it.
pub(crate) fn focus_tab(window: u64, tab: Uuid) {
    if find(window).is_some() {
        crate::features::spaces::bar::run(&format!("select:{tab}"));
    }
}

/// A page that painted (or failed) no longer needs its stand-in.
pub(crate) fn on_page_event(cx: &AppContext, tab: Uuid, event: &onyx_engine::PageEvent) {
    use onyx_engine::PageEvent;
    if !matches!(
        event,
        PageEvent::FirstPaint
            | PageEvent::LoadFinished
            | PageEvent::LoadFailed { .. }
            | PageEvent::CertificateError { .. }
    ) {
        return;
    }
    let Some(b) = for_context(cx) else { return };
    VIEWS.with(|v| {
        if let Some(views) = v.borrow().get(&b.id)
            && let Some(p) = views.panes.iter().find(|p| p.tab() == tab)
        {
            p.hide_cover();
        }
    });
}

/// What a sleeping tab's pane shows: its last snapshot, else its space's theme with the tab's
/// icon and name.
fn stand_in(b: &crate::features::window::Browser, tab: Uuid, w: f64, h: f64) -> Option<Retained<objc2_app_kit::NSImage>> {
    use objc2::AnyThread;
    use objc2_app_kit::{NSBitmapImageRep, NSColor, NSFont, NSImage, NSImageScaling, NSImageView, NSTextAlignment, NSTextField};
    use objc2_foundation::{NSData, NSPoint, NSRect, NSSize, NSString};
    if let Some(jpeg) = b.pages.borrow().cache().snapshot(tab)
        && let Some(image) = NSImage::initWithData(NSImage::alloc(), &NSData::with_bytes(&jpeg))
    {
        return Some(image);
    }
    let mtm = b.cx.mtm;
    let (item, theme) = {
        let c = b.controller.borrow();
        let item = c.tree().item(tab)?.clone();
        let space = c.tree().space_id_of(tab)?;
        (item, onyx_browser::tint::space_theme(c.tree().space(space)?))
    };
    let frame = NSRect::new(NSPoint::ZERO, NSSize::new(w.max(1.0), h.max(1.0)));
    let root = NSView::initWithFrame(mtm.alloc::<NSView>(), frame);
    let backdrop = look::Backdrop::new(mtm, frame);
    backdrop.set_theme(theme, crate::features::themes::env(&b.cx));
    root.addSubview(&backdrop);
    let text = backdrop.resolved().map_or((0.0, 0.0, 0.0), |r| (r.text.0, r.text.1, r.text.2));
    let ink = NSColor::colorWithSRGBRed_green_blue_alpha(text.0 / 255.0, text.1 / 255.0, text.2 / 255.0, 0.85);
    let (mid_x, mid_y) = (w / 2.0, h / 2.0);
    let icon = match item.url() {
        Some(u) => b.favicons().image_or_monogram(u, 40.0),
        None => NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str("globe"), None)?,
    };
    let view = NSImageView::new(mtm);
    view.setImage(Some(&icon));
    view.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
    view.setContentTintColor(Some(&ink));
    view.setFrame(NSRect::new(NSPoint::new(mid_x - 20.0, mid_y + 6.0), NSSize::new(40.0, 40.0)));
    root.addSubview(&view);
    let title = item.display_title();
    let title = if title.is_empty() { item.url().and_then(|u| u.host_str()).unwrap_or("New tab") } else { title };
    let width = (w - 24.0).clamp(40.0, 420.0);
    let label = NSTextField::labelWithString(&NSString::from_str(title), mtm);
    label.setFont(Some(&NSFont::systemFontOfSize(15.0)));
    label.setTextColor(Some(&ink));
    label.setAlignment(NSTextAlignment::Center);
    label.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
    label.setFrame(NSRect::new(NSPoint::new(mid_x - width / 2.0, mid_y - 28.0), NSSize::new(width, 22.0)));
    root.addSubview(&label);
    let rep: Retained<NSBitmapImageRep> = root.bitmapImageRepForCachingDisplayInRect(frame)?;
    root.cacheDisplayInRect_toBitmapImageRep(frame, &rep);
    let image = NSImage::initWithSize(NSImage::alloc(), frame.size);
    image.addRepresentation(&rep);
    Some(image)
}

/// Presses `tab`'s stand-in through its accessibility action (the self-test's click).
pub(crate) fn press_cover(cx: &AppContext, tab: Uuid) -> bool {
    let Some(b) = for_context(cx) else { return false };
    let pane = VIEWS.with(|v| {
        v.borrow()
            .get(&b.id)
            .and_then(|views| views.panes.iter().find(|p| p.tab() == tab).cloned())
    });
    pane.is_some_and(|p| p.press_cover())
}

/// Whether `tab`'s pane currently shows a stand-in (the self-test asks).
pub(crate) fn pane_covered(cx: &AppContext, tab: Uuid) -> bool {
    let Some(b) = for_context(cx) else { return false };
    VIEWS.with(|v| {
        v.borrow()
            .get(&b.id)
            .and_then(|views| views.panes.iter().find(|p| p.tab() == tab).map(|p| p.has_cover()))
            .unwrap_or(false)
    })
}

#[cfg(test)]
mod tests {
    use super::container::ns_rect;
    use super::handle::delta_percent;
    use super::*;

    #[test]
    fn pane_rects_map_to_flipped_frames() {
        let r = ns_rect(Rect::new(10.0, 20.0, 300.0, 400.0));
        assert_eq!((r.origin.x, r.origin.y), (10.0, 20.0));
        assert_eq!((r.size.width, r.size.height), (300.0, 400.0));
    }

    #[test]
    fn drag_delta_to_percent() {
        // A 100 pt drag in an 800 pt row whose node spans half the bounds is 25 percent.
        assert_eq!(delta_percent(100.0, 400.0), 25.0);
        assert_eq!(delta_percent(100.0, 0.0), 0.0);
    }

    #[test]
    fn only_option_ignores_caps_lock() {
        assert!(only_option(
            NSEventModifierFlags::Option | NSEventModifierFlags::CapsLock
        ));
        assert!(!only_option(
            NSEventModifierFlags::Option | NSEventModifierFlags::Shift
        ));
        assert!(!only_option(NSEventModifierFlags::empty()));
    }
}
