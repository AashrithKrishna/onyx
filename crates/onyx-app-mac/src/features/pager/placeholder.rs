//! Stand-ins for what a neighbour space shows mid-swipe until it has a picture of its own: the
//! page area shows the tab's name and icon over the space's theme, and the sidebar column its
//! space name and tab titles. Made at idle, so a swipe never meets a blank or white area.

use objc2::rc::Retained;
use objc2::{AnyThread, MainThreadMarker};
use objc2_app_kit::{
    NSBitmapImageRep, NSColor, NSFont, NSImage, NSImageScaling, NSImageView, NSTextAlignment,
    NSTextField, NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onyx_core::model::{Item, ItemKind, Parent};
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::window::look::Backdrop;

/// What a tab is called when it has no title yet.
fn title_of(item: &Item) -> String {
    let title = item.display_title();
    if !title.is_empty() {
        return title.to_owned();
    }
    item.url()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_else(|| "New tab".to_owned())
}

fn icon_of(item: &Item) -> Option<Retained<NSImage>> {
    let b = crate::features::window::normal()?;
    b.favicons().image(item.url()?)
}

fn label(mtm: MainThreadMarker, text: &str, font: &NSFont, ink: &NSColor, frame: NSRect) -> Retained<NSTextField> {
    let l = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    l.setFont(Some(font));
    l.setTextColor(Some(ink));
    l.setFrame(frame);
    l
}

fn ink_of(backdrop: &Backdrop, alpha: f64) -> Retained<NSColor> {
    let (r, g, b) = backdrop.resolved().map_or((0.0, 0.0, 0.0), |r| (r.text.0, r.text.1, r.text.2));
    NSColor::colorWithSRGBRed_green_blue_alpha(r / 255.0, g / 255.0, b / 255.0, alpha)
}

/// `view` drawn into a picture.
fn picture(view: &NSView) -> Option<Retained<NSImage>> {
    let bounds = view.bounds();
    let rep: Retained<NSBitmapImageRep> = view.bitmapImageRepForCachingDisplayInRect(bounds)?;
    view.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
    let image = NSImage::initWithSize(NSImage::alloc(), bounds.size);
    image.addRepresentation(&rep);
    Some(image)
}

fn themed(cx: &AppContext, space: Uuid, frame: NSRect) -> Option<Retained<Backdrop>> {
    let theme = {
        let c = cx.controller.borrow();
        onyx_browser::tint::space_theme(c.tree().space(space)?)
    };
    let backdrop = Backdrop::new(cx.mtm, frame);
    backdrop.set_theme(theme, crate::features::themes::env(cx));
    Some(backdrop)
}

/// The tab selected in `space`.
fn selected_tab(cx: &AppContext, space: Uuid) -> Option<Item> {
    let c = cx.controller.borrow();
    let tab = *c.device().windows.first()?.selected_item_by_space.get(&space)?;
    c.tree().item(tab).cloned()
}

/// The page stand-in's title: the tab's, or the space's own name when it has no tab yet.
fn page_title(cx: &AppContext, space: Uuid, tab: Option<&Item>) -> String {
    match tab {
        Some(tab) => title_of(tab),
        None => {
            let c = cx.controller.borrow();
            c.tree().space(space).map(|s| s.name.clone()).unwrap_or_default()
        }
    }
}

/// The page area for `space`'s selected tab: its theme, the tab's icon and title.
pub(super) fn page(cx: &AppContext, space: Uuid, size: NSSize) -> Option<Retained<NSImage>> {
    let mtm = cx.mtm;
    let tab = selected_tab(cx, space);
    let frame = NSRect::new(NSPoint::ZERO, size);
    let root = NSView::new(mtm);
    root.setFrame(frame);
    let backdrop = themed(cx, space, frame)?;
    root.addSubview(&backdrop);
    let ink = ink_of(&backdrop, 0.85);
    let (mid_x, mid_y) = (size.width / 2.0, size.height / 2.0);
    let icon = tab.as_ref().and_then(icon_of).or_else(|| {
        NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str("globe"), None)
    });
    if let Some(icon) = icon {
        let view = NSImageView::new(mtm);
        view.setImage(Some(&icon));
        view.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
        view.setContentTintColor(Some(&ink));
        view.setFrame(NSRect::new(NSPoint::new(mid_x - 20.0, mid_y + 6.0), NSSize::new(40.0, 40.0)));
        root.addSubview(&view);
    }
    let width = (size.width - 80.0).clamp(80.0, 420.0);
    let title = label(
        mtm,
        &page_title(cx, space, tab.as_ref()),
        &NSFont::systemFontOfSize(15.0),
        &ink,
        NSRect::new(NSPoint::new(mid_x - width / 2.0, mid_y - 28.0), NSSize::new(width, 22.0)),
    );
    title.setAlignment(NSTextAlignment::Center);
    root.addSubview(&title);
    picture(&root)
}

/// The sidebar column of `space`: its name and the titles of its tabs, over nothing (the
/// window's own backdrop is the theme behind it).
pub(super) fn sidebar(cx: &AppContext, space: Uuid, size: NSSize) -> Option<Retained<NSImage>> {
    let mtm = cx.mtm;
    let frame = NSRect::new(NSPoint::ZERO, size);
    let root = NSView::new(mtm);
    root.setFrame(frame);
    let probe = themed(cx, space, frame)?;
    let ink = ink_of(&probe, 0.9);
    let quiet = ink_of(&probe, 0.7);
    let (name, rows) = {
        let c = cx.controller.borrow();
        let tree = c.tree();
        let name = tree.space(space)?.name.clone();
        let mut rows: Vec<Item> = Vec::new();
        for parent in [Parent::Pinned { space_id: space }, Parent::Tabs { space_id: space }] {
            rows.extend(tree.children(&parent).into_iter().cloned());
        }
        (name, rows)
    };
    let pad = 14.0;
    let mut y = size.height - 64.0;
    root.addSubview(&label(
        mtm,
        &name,
        &NSFont::boldSystemFontOfSize(15.0),
        &ink,
        NSRect::new(NSPoint::new(pad, y), NSSize::new(size.width - 2.0 * pad, 22.0)),
    ));
    y -= 20.0;
    for item in rows.iter().filter(|i| matches!(i.kind, ItemKind::Tab { .. })).take(14) {
        y -= 30.0;
        if y < 60.0 {
            break;
        }
        if let Some(icon) = icon_of(item) {
            let view = NSImageView::new(mtm);
            view.setImage(Some(&icon));
            view.setFrame(NSRect::new(NSPoint::new(pad + 4.0, y + 3.0), NSSize::new(16.0, 16.0)));
            root.addSubview(&view);
        }
        root.addSubview(&label(
            mtm,
            &title_of(item),
            &NSFont::systemFontOfSize(13.0),
            &quiet,
            NSRect::new(NSPoint::new(pad + 28.0, y), NSSize::new(size.width - 2.0 * pad - 28.0, 18.0)),
        ));
    }
    picture(&root)
}

/// What the page stand-in for `space` is made from: it is made again only when this changes.
pub(super) fn page_key(cx: &AppContext, space: Uuid, size: NSSize) -> Option<String> {
    let tab = selected_tab(cx, space);
    let theme = {
        let c = cx.controller.borrow();
        onyx_browser::tint::space_theme(c.tree().space(space)?)
    };
    Some(format!(
        "{}|{:?}|{theme:?}|{}x{}",
        page_title(cx, space, tab.as_ref()),
        tab.as_ref().and_then(Item::url),
        size.width,
        size.height
    ))
}

/// The same for the sidebar stand-in.
pub(super) fn sidebar_key(cx: &AppContext, space: Uuid, size: NSSize) -> Option<String> {
    let c = cx.controller.borrow();
    let tree = c.tree();
    let mut key = format!("{}|{}x{}", tree.space(space)?.name, size.width, size.height);
    for parent in [Parent::Pinned { space_id: space }, Parent::Tabs { space_id: space }] {
        for item in tree.children(&parent) {
            key.push_str(&format!("|{}", title_of(item)));
        }
    }
    Some(key)
}
