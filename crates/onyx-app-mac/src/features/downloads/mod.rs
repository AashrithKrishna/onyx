//! Step 13c: the downloads UI. Plan: `docs/superpowers/plans/2026-12-05-onyx-step-13.md`
//! (Tasks 13, 14 and 16).
//!
//! The security feature still decides where a file goes, warns before a dangerous type and
//! quarantines it; this feature only watches (through the engine's download observer) and shows:
//! a toolbar indicator, a popover, a flight animation, Quick Look, and the Library's section.

pub mod flight;
pub mod indicator;
pub mod library_body;
pub mod popover;
pub mod preview;
pub mod store_io;
pub mod tidy;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::OnceLock;

use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibility, NSButton, NSPasteboard, NSPasteboardTypeString, NSPopover,
    NSPopoverBehavior, NSScrollView, NSStackView, NSTextField, NSUserInterfaceLayoutOrientation,
    NSView, NSViewController, NSWorkspace,
};
use objc2_foundation::{NSArray, NSRect, NSRectEdge, NSString, NSURL};
use onyx_settings::{Info, Key, Registry as Settings, Tab, Widget};
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::boosts::fn_target::FnTarget;
use crate::features::window::{browser, find, for_context};
use crate::features::Feature;
use indicator::Indicator;
use popover::{Action, RowCtx};

pub struct Downloads;

pub static FEATURE: Downloads = Downloads;

struct Keys {
    animation: Key<bool>,
    animation_ms: Key<u32>,
    popup: Key<String>,
    keep: Key<u32>,
}

static KEYS: OnceLock<Keys> = OnceLock::new();

/// The popover's anchor, from `downloads.popup_position`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    /// Below the indicator in the toolbar.
    Toolbar,
    /// Beside the sidebar, near its bottom bar.
    Sidebar,
}

pub fn popover_anchor(setting: &str) -> Anchor {
    if setting == "sidebar" { Anchor::Sidebar } else { Anchor::Toolbar }
}

thread_local! {
    static INDICATORS: RefCell<Vec<Rc<Indicator>>> = const { RefCell::new(Vec::new()) };
    static POPOVER: RefCell<Option<Open>> = const { RefCell::new(None) };
    static OBSERVING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The popover that is showing, and what fills it.
struct Open {
    popover: Retained<NSPopover>,
    list: Retained<NSStackView>,
    /// Serves the rows, which are rebuilt on every change.
    target: Retained<FnTarget>,
    /// Serves the "Clear finished" button, built once.
    _button_target: Retained<FnTarget>,
}

fn setting_bool(cx: &AppContext, f: impl Fn(&Keys) -> &Key<bool>) -> bool {
    KEYS.get().is_none_or(|k| cx.settings.borrow().get(f(k)))
}

// MARK: - Redrawing

/// Redraws every view of the list: the indicators, the popover, the Library section.
pub fn refresh() {
    let model = store_io::with(|m| indicator::model(&m.list, m.unseen.len()));
    if let Some(model) = model {
        INDICATORS.with(|i| {
            i.borrow_mut().retain(|ind| find(ind.window).is_some());
            for ind in i.borrow().iter() {
                ind.apply(&model);
            }
        });
    }
    fill_popover();
    crate::features::library::reload_downloads();
}

fn fill_popover() {
    POPOVER.with(|p| {
        let p = p.borrow();
        let (Some(open), Some(cx)) = (p.as_ref(), crate::context::context()) else {
            return;
        };
        let mtm = cx.mtm;
        for v in open.list.arrangedSubviews().iter() {
            open.list.removeArrangedSubview(&v);
            v.removeFromSuperview();
        }
        open.target.reset();
        let items = store_io::items();
        if items.is_empty() {
            let t = NSTextField::labelWithString(&NSString::from_str("Downloads show up here."), mtm);
            open.list.addArrangedSubview(&t);
            return;
        }
        let (needs, trashed) =
            store_io::with(|m| (m.needs_check.clone(), m.trashed.clone())).unwrap_or_default();
        for item in &items {
            let ctx = RowCtx {
                exists: item.path.as_deref().is_some_and(Path::exists),
                trashed: trashed.contains(&item.id),
                needs_check: needs.contains(&item.id),
                eta: store_io::with(|m| m.list.eta(item.id, store_io::now())).flatten(),
            };
            open.list
                .addArrangedSubview(&popover::row_view(mtm, &open.target, item, &ctx, perform));
        }
    });
}

// MARK: - The popover

fn toggle_popover(window: u64) {
    if POPOVER.with(|p| p.borrow_mut().take()).is_some_and(|o| {
        o.popover.close();
        true
    }) {
        return;
    }
    let (Some(b), Some(ind)) = (
        find(window),
        INDICATORS.with(|i| i.borrow().iter().find(|i| i.window == window).cloned()),
    ) else {
        return;
    };
    let cx = &b.cx;
    let mtm = cx.mtm;
    let target = FnTarget::new(mtm);
    let rows_target = FnTarget::new(mtm);
    let list = NSStackView::new(mtm);
    list.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    list.setSpacing(10.0);
    let scroll = NSScrollView::new(mtm);
    scroll.setHasVerticalScroller(true);
    scroll.setDocumentView(Some(&list));
    scroll.setFrame(NSRect::new(
        objc2_foundation::NSPoint::ZERO,
        objc2_foundation::NSSize::new(380.0, 320.0),
    ));
    // SAFETY: a plain push button; the target is bound below.
    let clear = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str("Clear finished"), None, None, mtm) };
    clear.setAccessibilityLabel(Some(&NSString::from_str("Clear finished downloads")));
    target.bind(&clear, |_| {
        store_io::with(|m| m.list.clear_finished());
        store_io::schedule_save();
        refresh();
    });
    // SAFETY: a plain push button; the target is bound below.
    let tidy = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str("Tidy downloads\u{2026}"), None, None, mtm) };
    tidy.setAccessibilityLabel(Some(&NSString::from_str("Tidy downloads")));
    target.bind(&tidy, |_| {
        if let Some(cx) = crate::context::context() {
            tidy::run(&cx);
        }
    });
    let column = NSStackView::new(mtm);
    column.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    column.setSpacing(8.0);
    column.addArrangedSubview(&scroll);
    column.addArrangedSubview(&tidy);
    column.addArrangedSubview(&clear);
    column.setFrame(NSRect::new(
        objc2_foundation::NSPoint::ZERO,
        objc2_foundation::NSSize::new(380.0, 360.0),
    ));
    let controller = NSViewController::new(mtm);
    controller.setView(&column);
    let popover = NSPopover::new(mtm);
    popover.setContentViewController(Some(&controller));
    popover.setBehavior(NSPopoverBehavior::Transient);
    let setting = KEYS
        .get()
        .map(|k| cx.settings.borrow().get(&k.popup))
        .unwrap_or_default();
    match popover_anchor(&setting) {
        Anchor::Toolbar => {
            popover.showRelativeToRect_ofView_preferredEdge(ind.view.bounds(), &ind.view, NSRectEdge::MinY);
        }
        Anchor::Sidebar => {
            let side = b.sidebar.view();
            let bounds = side.bounds();
            let bottom = NSRect::new(bounds.origin, objc2_foundation::NSSize::new(bounds.size.width, 24.0));
            // Open toward the page: the right of a left sidebar, the left of a right one.
            let edge = match b.sidebar_edge() {
                onyx_core::layout::Edge::Left => NSRectEdge::MaxX,
                onyx_core::layout::Edge::Right => NSRectEdge::MinX,
            };
            popover.showRelativeToRect_ofView_preferredEdge(bottom, &side, edge);
        }
    }
    POPOVER.with(|p| {
        *p.borrow_mut() = Some(Open {
            popover,
            list,
            target: rows_target,
            _button_target: target,
        });
    });
    // Looking at the list clears "finished and unseen".
    store_io::with(|m| m.unseen.clear());
    refresh();
}

// MARK: - Actions

/// Does `action` for download `id`.
pub fn perform(action: Action, id: Uuid) {
    let item = store_io::with(|m| m.list.get(id).cloned()).flatten();
    let Some(item) = item else { return };
    let path = item.path.clone().filter(|p| p.exists());
    match action {
        Action::Cancel => {
            store_io::with(|m| m.list.cancel(id, store_io::now()));
            onyx_engine_webkit::cancel_download(id);
        }
        Action::Open => {
            if let Some(p) = &path {
                NSWorkspace::sharedWorkspace().openURL(&file_url(p));
            }
        }
        Action::ShowInFinder => {
            if let Some(p) = &path {
                NSWorkspace::sharedWorkspace()
                    .activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[file_url(p)]));
            }
        }
        Action::QuickLook => {
            let files: Vec<_> = preview::previewable(&[&item], &|p| p.exists())
                .into_iter()
                .map(Path::to_path_buf)
                .collect();
            preview::show(&files);
        }
        Action::MoveToTrash | Action::Delete => {
            if let Some(p) = &path {
                trash(p, id);
            }
            store_io::with(|m| m.needs_check.remove(&id));
        }
        Action::CopyLink => {
            let pb = NSPasteboard::generalPasteboard();
            pb.clearContents();
            // SAFETY: an immutable extern static.
            let ty = unsafe { NSPasteboardTypeString };
            pb.setString_forType(&NSString::from_str(item.url.as_str()), ty);
        }
        Action::Remove => {
            store_io::with(|m| {
                m.list.remove(id);
                m.needs_check.remove(&id);
                m.trashed.remove(&id);
                m.unseen.remove(&id);
            });
        }
        Action::Keep => {
            store_io::with(|m| m.needs_check.remove(&id));
        }
        Action::TryAgain => {
            if let Some(page) = browser().and_then(|b| b.shown_page()) {
                page.download_url(&item.url);
            }
        }
    }
    store_io::schedule_save();
    refresh();
}

fn file_url(p: &Path) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(&p.to_string_lossy()))
}

/// Moves `p` to the Trash; on success the record says "Moved to Trash".
fn trash(p: &Path, id: Uuid) {
    let urls = NSArray::from_retained_slice(&[file_url(p)]);
    let done = block2::RcBlock::new(
        move |_moved: std::ptr::NonNull<objc2_foundation::NSDictionary<NSURL, NSURL>>,
              err: *mut objc2_foundation::NSError| {
            if err.is_null() {
                store_io::with(|m| m.trashed.insert(id));
                refresh();
            }
        },
    );
    NSWorkspace::sharedWorkspace().recycleURLs_completionHandler(&urls, Some(&done));
}

// MARK: - The feature

impl Feature for Downloads {
    fn register_settings(&self, settings: &mut Settings) {
        let k = Keys {
            animation: settings.register(
                "downloads.animation",
                true,
                "Download animation",
                &["flight", "motion", "icon flies"],
            ),
            animation_ms: settings.register(
                "downloads.animation_ms",
                1000u32,
                "Download animation length (milliseconds)",
                &["flight", "duration", "speed"],
            ),
            popup: settings.register(
                "downloads.popup_position",
                "toolbar".to_string(),
                "Downloads list position",
                &["popup", "popover", "toolbar", "sidebar"],
            ),
            keep: settings.register(
                "downloads.keep_records",
                200u32,
                "Downloads to remember",
                &["history", "records", "list length"],
            ),
        };
        settings.describe(
            "downloads.animation_ms",
            Info {
                tab: Tab::General,
                widget: Widget::Stepper { min: 200.0, max: 3000.0, step: 100.0 },
                help: "200 to 3000. Reduce Motion turns the animation off.",
                applied: true,
            },
        );
        settings.describe(
            "downloads.popup_position",
            Info {
                tab: Tab::General,
                widget: Widget::Popup(&[("toolbar", "Toolbar"), ("sidebar", "Sidebar")]),
                help: "",
                applied: true,
            },
        );
        settings.describe(
            "downloads.keep_records",
            Info {
                tab: Tab::General,
                widget: Widget::Stepper { min: 20.0, max: 1000.0, step: 10.0 },
                help: "Older downloads leave the list. Files are never deleted.",
                applied: true,
            },
        );
        let _ = KEYS.set(k);
    }

    fn install(&self, cx: &AppContext) {
        let Some(b) = for_context(cx) else { return };
        let keep = KEYS
            .get()
            .map_or(200, |k| cx.settings.borrow().get(&k.keep).clamp(20, 1000)) as usize;
        store_io::init(&cx.data_dir, keep);
        let id = b.id;
        let ind = Rc::new(Indicator::new(cx.mtm, id, move || toggle_popover(id)));
        INDICATORS.with(|i| i.borrow_mut().push(ind));
        if !OBSERVING.replace(true) {
            onyx_engine_webkit::set_download_observer(Rc::new(store_io::Observer {
                changed: Rc::new(refresh),
                started: Rc::new(on_started),
            }));
            // The saved list loads after the first frame, never before.
            dispatch2::DispatchQueue::main().exec_async(|| {
                store_io::load();
                refresh();
            });
        }
    }

    fn toolbar_items(&self, cx: &AppContext) -> Vec<(&'static str, Retained<NSView>)> {
        let Some(b) = for_context(cx) else { return Vec::new() };
        INDICATORS.with(|i| {
            i.borrow()
                .iter()
                .find(|ind| ind.window == b.id)
                .map(|ind| vec![("downloads.indicator", Retained::into_super(ind.view.clone()))])
                .unwrap_or_default()
        })
    }

    fn on_action(&self, cx: &AppContext, action: &str) -> bool {
        if action == "settings.changed:downloads.keep_records"
            && let Some(k) = KEYS.get()
        {
            let keep = cx.settings.borrow().get(&k.keep).clamp(20, 1000) as usize;
            store_io::with(|m| m.list.set_keep(keep));
            store_io::schedule_save();
            refresh();
        }
        false
    }

    fn on_quit(&self, _cx: &AppContext) {
        store_io::save_now();
    }
}

/// Dims the indicator for an instant and back: the quiet version of the flight.
fn pulse(window: u64) {
    let ind = INDICATORS.with(|i| i.borrow().iter().find(|i| i.window == window).cloned());
    if let Some(ind) = ind {
        ind.view.setAlphaValue(0.4);
        let _ = dispatch2::DispatchQueue::main().after(
            dispatch2::DispatchTime::try_from(std::time::Duration::from_millis(180)).expect("a short delay"),
            move || {
                let ind = INDICATORS.with(|i| i.borrow().iter().find(|i| i.window == window).cloned());
                if let Some(ind) = ind {
                    ind.view.setAlphaValue(1.0);
                }
            },
        );
    }
}

/// A download started: fly an icon to the indicator, if allowed.
fn on_started() {
    let Some(b) = browser() else { return };
    let cx = &b.cx;
    let reduce = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
    let animation = setting_bool(cx, |k| &k.animation);
    if flight::should_pulse(animation, reduce) {
        pulse(b.id);
    }
    if !flight::should_fly(animation, reduce) {
        return;
    }
    let ms = KEYS.get().map_or(1000, |k| cx.settings.borrow().get(&k.animation_ms));
    let Some(ind) = INDICATORS.with(|i| i.borrow().iter().find(|i| i.window == b.id).cloned()) else {
        return;
    };
    let bounds = cx.content.bounds();
    let from = (bounds.size.width / 2.0, bounds.size.height / 2.0);
    let centre = objc2_foundation::NSPoint::new(
        ind.view.bounds().size.width / 2.0,
        ind.view.bounds().size.height / 2.0,
    );
    let to = cx.content.convertPoint_fromView(centre, Some(&ind.view));
    flight::fly(&cx.content, from, (to.x, to.y), ms);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popover_anchor_follows_setting() {
        assert_eq!(popover_anchor("toolbar"), Anchor::Toolbar);
        assert_eq!(popover_anchor("sidebar"), Anchor::Sidebar);
        assert_eq!(popover_anchor("nonsense"), Anchor::Toolbar);
        assert_eq!(popover_anchor(""), Anchor::Toolbar);
    }

    #[test]
    fn downloads_settings_register_with_the_plan_defaults() {
        let mut s = Settings::default();
        FEATURE.register_settings(&mut s);
        assert_eq!(s.value_json("downloads.animation"), Some(true.into()));
        assert_eq!(s.value_json("downloads.animation_ms"), Some(1000.into()));
        assert_eq!(s.value_json("downloads.popup_position"), Some("toolbar".into()));
        assert_eq!(s.value_json("downloads.keep_records"), Some(200.into()));
    }
}
