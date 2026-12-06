//! The Media section: images, videos and audio from recent history, as a grid with a filter by
//! type. A card shows the site's favicon when one is cached, else a symbol for the type; nothing
//! is fetched to build it. Clicking a card opens its page; finished downloads that are media join
//! the list and open the file.

use std::cell::RefCell;
use onyx_core::fonts::{Text, Weight};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, define_class, sel};
use objc2::runtime::NSObject;
use objc2_app_kit::{
    NSAccessibility, NSButton, NSImageScaling, NSImageView, NSLineBreakMode,
    NSPopUpButton, NSStackView, NSStackViewGravity, NSTextAlignment,
    NSView,
};
use objc2_foundation::{NSEdgeInsets, NSPoint, NSRect, NSSize, NSString};
use onyx_downloads::list::{Item, State as DownloadState};
use onyx_history::media::kind_of_filename;
use onyx_history::url_utils::host_of;
use onyx_history::{HistoryRow, MediaItem, MediaKind};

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
    root: Retained<NSView>,
    empty: Option<Retained<NSView>>,
    items: Vec<MediaItem>,
    /// The file to open for a card that is a download, by the same index as `items`.
    files: Vec<Option<std::path::PathBuf>>,
}

thread_local! {
    /// One per window's Library.
    static STATE: RefCell<Vec<State>> = const { RefCell::new(Vec::new()) };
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
            let mine = |s: &&State| std::ptr::eq(&*s.target, self);
            let file = STATE.with(|s| {
                s.borrow()
                    .iter()
                    .find(mine)
                    .and_then(|s| s.files.get(b.tag() as usize).cloned().flatten())
            });
            if let Some(f) = file {
                objc2_app_kit::NSWorkspace::sharedWorkspace().openURL(
                    &objc2_foundation::NSURL::fileURLWithPath(&NSString::from_str(&f.to_string_lossy())),
                );
                return;
            }
            let url = STATE.with(|s| {
                s.borrow()
                    .iter()
                    .find(mine)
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
    let scroll = crate::features::sidebar::PlainScroll::new(mtm);
    scroll.setDrawsBackground(false);
    scroll.setHasVerticalScroller(true);
    scroll.setAutohidesScrollers(true);
    scroll.setDocumentView(Some(&grid));
    let clip = scroll.contentView();
    grid.setTranslatesAutoresizingMaskIntoConstraints(false);
    grid.topAnchor().constraintEqualToAnchor(&clip.topAnchor()).setActive(true);
    // A document view shorter than its clip view sits at the bottom of it; this keeps the rows
    // at the top.
    grid.heightAnchor()
        .constraintGreaterThanOrEqualToAnchor(&clip.heightAnchor())
        .setActive(true);
    for (a, b) in [
        (grid.leadingAnchor(), clip.leadingAnchor()),
        (grid.trailingAnchor(), clip.trailingAnchor()),
    ] {
        a.constraintEqualToAnchor(&b).setActive(true);
    }

    let root = NSView::new(mtm);
    for v in [&*filter as &NSView, &scroll] {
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
    ] {
        a.constraintEqualToAnchor(&b).setActive(true);
    }
    scroll
        .bottomAnchor()
        .constraintEqualToAnchor(&root.bottomAnchor())
        .setActive(true);

    STATE.with(|s| {
        s.borrow_mut().push(State {
            target,
            filter,
            grid,
            root: root.clone(),
            empty: None,
            items: Vec::new(),
            files: Vec::new(),
        });
    });
    root
}

/// Drops the closed window's state, so nothing keeps drawing into its dead views.
pub fn forget(window: &objc2_app_kit::NSWindow) {
    STATE.with(|s| {
        s.borrow_mut()
            .retain(|st| !st.root.window().is_some_and(|w| std::ptr::eq(&*w, window)));
    });
}

/// Picks filter entry `index` (0 is "All media", then Image, Video, Audio) and redraws; the
/// self-test uses it to reach the "nothing of this type" state.
pub fn select_filter(cx: &AppContext, index: isize) {
    let filter = STATE.with(|s| {
        let s = s.borrow();
        let at = s
            .iter()
            .position(|s| s.root.window().is_some_and(|w| std::ptr::eq(&*w, &*cx.window)))?;
        Some(s[at].filter.clone())
    });
    if let Some(f) = filter {
        f.selectItemAtIndex(index);
        reload(cx);
    }
}

/// Re-reads history and rebuilds the grid for the chosen filter.
pub fn reload(cx: &AppContext) {
    // The Library of the window being drawn, never another window's.
    let Some((slot, target, index, grid, root)) = STATE.with(|s| {
        let s = s.borrow();
        let at = s
            .iter()
            .position(|s| s.root.window().is_some_and(|w| std::ptr::eq(&*w, &*cx.window)))?;
        let st = &s[at];
        Some((at, st.target.clone(), st.filter.indexOfSelectedItem(), st.grid.clone(), st.root.clone()))
    }) else {
        return;
    };
    let kind = usize::try_from(index - 1).ok().and_then(|i| MediaKind::ALL.get(i)).copied();
    let history = super::panel().and_then(|p| p.history.media(cx, kind, LIMIT));
    let downloads = download_media(&crate::features::downloads::store_io::items(), kind, &|p| p.exists());
    let found = match history {
        None if downloads.is_empty() => None,
        h => Some(merge(h.unwrap_or_default(), downloads, LIMIT)),
    };
    let message = match &found {
        None => Some(("Can't read media", "Media can't be read by this version of Onyx.")),
        Some(items) if items.is_empty() && kind.is_none() => {
            Some(("No media yet", "Images, videos and audio you open show up here."))
        }
        Some(items) if items.is_empty() => {
            Some(("Nothing of this type", "Pages with this kind of media show up here."))
        }
        Some(_) => None,
    };
    // The empty state is a centred icon, title and line, like Boosts and Site rules.
    let old = STATE.with(|s| s.borrow_mut().get_mut(slot).and_then(|s| s.empty.take()));
    if let Some(old) = old {
        old.removeFromSuperview();
    }
    let empty = message.map(|(title, body)| {
        let view = style::empty_state(
            cx.mtm,
            "photo.on.rectangle",
            title,
            body,
            (&cx.typography.font(Text::Title, Weight::Bold), &cx.typography.font(Text::Body, Weight::Regular)),
            None,
        );
        // Below the filter, so the pop-up still takes clicks.
        root.addSubview_positioned_relativeTo(&view, objc2_app_kit::NSWindowOrderingMode::Below, None);
        style::pin(&view, &root, 0.0);
        view
    });
    for v in grid.arrangedSubviews() {
        grid.removeView(&v);
    }
    let (items, files): (Vec<_>, Vec<_>) = found.unwrap_or_default().into_iter().unzip();
    for (r, chunk) in items.chunks(COLUMNS).enumerate() {
        let row = style::hstack(cx.mtm, 12.0);
        for (c, item) in chunk.iter().enumerate() {
            let card = card(cx, &target, item, r * COLUMNS + c);
            row.addView_inGravity(&card, NSStackViewGravity::Leading);
        }
        grid.addView_inGravity(&row, NSStackViewGravity::Leading);
    }
    STATE.with(|s| {
        if let Some(s) = s.borrow_mut().get_mut(slot) {
            s.items = items;
            s.files = files;
            s.empty = empty;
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
        .and_then(|u| style::site_icon(cx, &u, 36.0))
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
        (title.as_str(), cx.typography.font(Text::Body, Weight::Regular), 1.0, 30.0),
        (host.as_str(), cx.typography.font(Text::Caption, Weight::Regular), 0.6, 12.0),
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

/// Finished downloads that are an image, video or audio (of `kind`, if given) and still on disk,
/// as media cards that open the file. The row's URL is where the file came from.
fn download_media(
    items: &[Item],
    kind: Option<MediaKind>,
    exists: &dyn Fn(&std::path::Path) -> bool,
) -> Vec<(MediaItem, Option<std::path::PathBuf>)> {
    items
        .iter()
        .filter(|i| i.state == DownloadState::Done && !i.private)
        .filter_map(|i| {
            let path = i.path.as_ref().filter(|p| exists(p))?;
            let k = kind_of_filename(&i.name)?;
            (kind.is_none() || kind == Some(k)).then(|| {
                let when = i.finished.unwrap_or(i.started) as i64;
                let row = HistoryRow {
                    id: 0,
                    url: i.url.to_string(),
                    title: i.name.clone(),
                    visit_count: 1,
                    first_visit: when,
                    last_visit: when,
                };
                (MediaItem { row, kind: k }, Some(path.clone()))
            })
        })
        .collect()
}

/// History cards and download cards, newest first, at most `limit`.
fn merge(
    history: Vec<MediaItem>,
    downloads: Vec<(MediaItem, Option<std::path::PathBuf>)>,
    limit: usize,
) -> Vec<(MediaItem, Option<std::path::PathBuf>)> {
    let mut all: Vec<_> = history.into_iter().map(|m| (m, None)).chain(downloads).collect();
    all.sort_by_key(|(m, _)| std::cmp::Reverse(m.row.last_visit));
    all.truncate(limit);
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use url::Url;
    use uuid::Uuid;

    fn dl(name: &str, state: DownloadState, finished: f64) -> Item {
        Item {
            id: Uuid::new_v4(),
            url: Url::parse("https://x.test/f").unwrap(),
            name: name.into(),
            path: Some(format!("/d/{name}").into()),
            received: 1,
            total: Some(1),
            state,
            started: 1.0,
            finished: Some(finished),
            private: false,
            quarantined: None,
        }
    }

    #[test]
    fn downloads_join_media_by_type_and_state() {
        let items = [
            dl("a.png", DownloadState::Done, 50.0),
            dl("b.mp3", DownloadState::Done, 10.0),
            dl("c.pdf", DownloadState::Done, 60.0),
            dl("d.mp4", DownloadState::Cancelled, 70.0),
        ];
        let all = download_media(&items, None, &|_| true);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].0.kind, MediaKind::Image);
        assert_eq!(download_media(&items, Some(MediaKind::Audio), &|_| true).len(), 1);
        assert!(download_media(&items, None, &|_| false).is_empty());
    }

    #[test]
    fn merge_is_newest_first_and_capped() {
        let items = [dl("a.png", DownloadState::Done, 50.0), dl("b.mp3", DownloadState::Done, 10.0)];
        let d = download_media(&items, None, &|_| true);
        let hist = MediaItem {
            row: HistoryRow { id: 1, url: "https://h.test/x.jpg".into(), title: "h".into(), visit_count: 1, first_visit: 30, last_visit: 30 },
            kind: MediaKind::Image,
        };
        let m = merge(vec![hist], d, 2);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].0.row.last_visit, 50);
        assert_eq!(m[1].0.row.last_visit, 30);
        assert!(m[1].1.is_none());
    }
}
