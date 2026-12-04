//! The Media section: images, videos and audio from recent history, as a grid with a filter by
//! type. A card shows the site's favicon when one is cached, else a symbol for the type; nothing
//! is fetched to build it. Clicking a card opens its page. Downloads' media will join once the
//! downloads list exists (`onyx_history::media::kind_of_filename` is ready for it).

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, sel};
use objc2::runtime::NSObject;
use objc2_app_kit::{
    NSAccessibility, NSButton, NSImageScaling, NSImageView, NSLineBreakMode,
    NSPopUpButton, NSScrollView, NSStackView, NSStackViewGravity, NSTextAlignment, NSTextField,
    NSView,
};
use objc2_foundation::{NSEdgeInsets, NSPoint, NSRect, NSSize, NSString};
use onyx_history::url_utils::host_of;
use onyx_history::{MediaItem, MediaKind};

use super::style::{self, ink, light};
use crate::context::{AppContext, context};

/// Newest media pages shown.
const LIMIT: usize = 120;
const COLUMNS: usize = 3;
const CARD: (f64, f64) = (112.0, 104.0);
/// "All media", then each kind in `MediaKind::ALL` order.
const ALL_LABEL: &str = "All media";

struct State {
    target: Retained<MediaTarget>,
    filter: Retained<NSPopUpButton>,
    grid: Retained<NSStackView>,
    empty: Retained<NSTextField>,
    items: Vec<MediaItem>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

define_class!(
    /// Target for the filter popup and the cards.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxLibraryMediaTarget"]
    struct MediaTarget;

    impl MediaTarget {
        #[unsafe(method(mediaFilterChanged:))]
        fn filter_changed(&self, _sender: Option<&AnyObject>) {
            if let Some(cx) = context() {
                reload(&cx);
            }
        }

        #[unsafe(method(openMedia:))]
        fn open_media(&self, sender: Option<&AnyObject>) {
            let Some(b) = sender.and_then(|s| s.downcast_ref::<NSButton>()) else { return };
            let url = STATE.with(|s| {
                s.borrow()
                    .as_ref()
                    .and_then(|s| s.items.get(b.tag() as usize))
                    .map(|m| m.row.url.clone())
            });
            if let (Some(url), Some(p)) = (url, super::panel()) {
                p.activate(&format!("history|{url}"));
            }
        }
    }
);

fn symbol_for(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Image => "photo",
        MediaKind::Video => "play.rectangle",
        MediaKind::Audio => "waveform",
    }
}

/// The section's view; call once. Its content fills on `reload`.
pub fn view(cx: &AppContext) -> Retained<NSView> {
    let mtm = cx.mtm;
    // SAFETY: plain NSObject subclass init.
    let target: Retained<MediaTarget> = unsafe { objc2::msg_send![MediaTarget::alloc(mtm), init] };
    let target_obj: &AnyObject = &target;

    // SAFETY: `MediaTarget` implements the action and lives in `STATE` for the whole run.
    let filter = unsafe {
        let p = NSPopUpButton::initWithFrame_pullsDown(
            NSPopUpButton::alloc(mtm),
            NSRect::ZERO,
            false,
        );
        p.setTarget(Some(target_obj));
        p.setAction(Some(sel!(mediaFilterChanged:)));
        p
    };
    for title in std::iter::once(ALL_LABEL).chain(MediaKind::ALL.map(MediaKind::label)) {
        filter.addItemWithTitle(&NSString::from_str(title));
    }
    filter.setAccessibilityLabel(Some(&NSString::from_str("Filter by type")));

    let grid = style::vstack(mtm, 12.0);
    grid.setEdgeInsets(NSEdgeInsets { top: 4.0, left: 16.0, bottom: 20.0, right: 16.0 });
    let scroll = NSScrollView::new(mtm);
    scroll.setDrawsBackground(false);
    scroll.setHasVerticalScroller(true);
    scroll.setAutohidesScrollers(true);
    scroll.setDocumentView(Some(&grid));
    let clip = scroll.contentView();
    grid.setTranslatesAutoresizingMaskIntoConstraints(false);
    grid.topAnchor().constraintEqualToAnchor(&clip.topAnchor()).setActive(true);
    for (a, b) in [
        (grid.leadingAnchor(), clip.leadingAnchor()),
        (grid.trailingAnchor(), clip.trailingAnchor()),
    ] {
        a.constraintEqualToAnchor(&b).setActive(true);
    }

    let empty = style::label(mtm, "", &cx.typography.font(13.0, false), &ink(0.75));
    let root = NSView::new(mtm);
    for v in [&*filter as &NSView, &scroll, &empty] {
        root.addSubview(v);
        v.setTranslatesAutoresizingMaskIntoConstraints(false);
    }
    filter
        .leadingAnchor()
        .constraintEqualToAnchor_constant(&root.leadingAnchor(), 24.0)
        .setActive(true);
    filter
        .topAnchor()
        .constraintEqualToAnchor_constant(&root.topAnchor(), 20.0)
        .setActive(true);
    scroll
        .topAnchor()
        .constraintEqualToAnchor_constant(&filter.bottomAnchor(), 14.0)
        .setActive(true);
    for (a, b) in [
        (scroll.leadingAnchor(), root.leadingAnchor()),
        (scroll.trailingAnchor(), root.trailingAnchor()),
        (empty.centerXAnchor(), root.centerXAnchor()),
    ] {
        a.constraintEqualToAnchor(&b).setActive(true);
    }
    for (a, b) in [
        (scroll.bottomAnchor(), root.bottomAnchor()),
        (empty.centerYAnchor(), root.centerYAnchor()),
    ] {
        a.constraintEqualToAnchor(&b).setActive(true);
    }

    STATE.with(|s| {
        *s.borrow_mut() = Some(State { target, filter, grid, empty, items: Vec::new() });
    });
    root
}

/// Re-reads history and rebuilds the grid for the chosen filter.
pub fn reload(cx: &AppContext) {
    let Some((target, index, grid, empty)) = STATE.with(|s| {
        s.borrow().as_ref().map(|s| {
            (s.target.clone(), s.filter.indexOfSelectedItem(), s.grid.clone(), s.empty.clone())
        })
    }) else {
        return;
    };
    let kind = usize::try_from(index - 1).ok().and_then(|i| MediaKind::ALL.get(i)).copied();
    let found = super::panel().and_then(|p| p.history.media(cx, kind, LIMIT));
    let message = match &found {
        None => "Media can't be read by this version of Onyx.",
        Some(items) if items.is_empty() && kind.is_none() => {
            "No media yet. Images, videos and audio you open show up here."
        }
        Some(items) if items.is_empty() => "Nothing of this type in your recent history.",
        Some(_) => "",
    };
    empty.setStringValue(&NSString::from_str(message));
    empty.setHidden(message.is_empty());
    for v in grid.arrangedSubviews() {
        grid.removeView(&v);
    }
    let items = found.unwrap_or_default();
    for (r, chunk) in items.chunks(COLUMNS).enumerate() {
        let row = style::hstack(cx.mtm, 12.0);
        for (c, item) in chunk.iter().enumerate() {
            let card = card(cx, &target, item, r * COLUMNS + c);
            row.addView_inGravity(&card, NSStackViewGravity::Leading);
        }
        grid.addView_inGravity(&row, NSStackViewGravity::Leading);
    }
    STATE.with(|s| {
        if let Some(s) = s.borrow_mut().as_mut() {
            s.items = items;
        }
    });
}

fn card(cx: &AppContext, target: &MediaTarget, item: &MediaItem, index: usize) -> Retained<NSView> {
    let mtm: MainThreadMarker = cx.mtm;
    let (w, h) = CARD;
    let url = &item.row.url;
    let host = host_of(url).unwrap_or_default();
    let title = if item.row.title.is_empty() { &host } else { &item.row.title };

    let holder = NSView::new(mtm);
    holder.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(w, h)));
    let icon = url::Url::parse(url)
        .ok()
        .and_then(|u| crate::features::window::browser()?.favicons().image(&u))
        .or_else(|| style::symbol(symbol_for(item.kind)));
    if let Some(icon) = icon {
        let image = NSImageView::imageViewWithImage(&icon, mtm);
        image.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
        image.setContentTintColor(Some(&ink(0.75)));
        image.setFrame(NSRect::new(NSPoint::new((w - 36.0) / 2.0, 54.0), NSSize::new(36.0, 36.0)));
        holder.addSubview(&image);
    }
    if let Some(badge) = style::symbol(symbol_for(item.kind)) {
        let b = NSImageView::imageViewWithImage(&badge, mtm);
        b.setContentTintColor(Some(&ink(0.6)));
        b.setFrame(NSRect::new(NSPoint::new(w - 22.0, h - 22.0), NSSize::new(14.0, 14.0)));
        holder.addSubview(&b);
    }
    for (text, font, alpha, y) in [
        (title.as_str(), cx.typography.font(12.5, false), 1.0, 30.0),
        (host.as_str(), cx.typography.font(11.0, false), 0.6, 12.0),
    ] {
        let l = style::label(mtm, text, &font, &ink(alpha));
        l.setAlignment(NSTextAlignment::Center);
        l.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
        l.setFrame(NSRect::new(NSPoint::new(8.0, y), NSSize::new(w - 16.0, 16.0)));
        holder.addSubview(&l);
    }

    let target_obj: &AnyObject = target;
    // SAFETY: `MediaTarget` implements `openMedia:` and `STATE` keeps it alive.
    let button = unsafe {
        NSButton::buttonWithTitle_target_action(
            &NSString::from_str(""),
            Some(target_obj),
            Some(sel!(openMedia:)),
            mtm,
        )
    };
    button.setBordered(false);
    button.setTag(index as isize);
    button.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(w, h)));
    button.setToolTip(Some(&NSString::from_str(url)));
    button.setAccessibilityLabel(Some(&NSString::from_str(&format!(
        "{}, {title}, {host}",
        item.kind.noun()
    ))));
    holder.addSubview(&button);

    let box_ = style::rounded(mtm, 12.0, &light(0.08), None);
    box_.setContentView(Some(&holder));
    box_.setTranslatesAutoresizingMaskIntoConstraints(false);
    box_.widthAnchor().constraintEqualToConstant(w).setActive(true);
    box_.heightAnchor().constraintEqualToConstant(h).setActive(true);
    Retained::into_super(box_)
}
