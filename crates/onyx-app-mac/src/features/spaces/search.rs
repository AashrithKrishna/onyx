//! The folder search field (Zen's `folders.search.hover-delay`): resting the pointer on a folder
//! row for `prefs.folder_search_hover_ms` shows a small search field in the row. Typing narrows
//! the folder's rows to `Controller::search_folder` matches (and the subfolders that hold them);
//! Escape or an empty field puts every row back.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSEvent, NSEventType, NSOutlineView, NSSearchField, NSTextField,
    NSUserInterfaceItemIdentification,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onyx_core::model::Parent;
use onyx_core::tree::TabTree;
use uuid::Uuid;

use super::rows::{Hit, hit};

const FIELD_HEIGHT: f64 = 22.0;
/// Room at the row's end for the folder's disclosure arrow (the sidebar's `TRAILING`).
const TRAILING: f64 = 22.0;

/// The open search: the folder, its field and outline, and the ids that match.
struct Open {
    folder: Uuid,
    field: Retained<NSSearchField>,
    outline: Retained<NSOutlineView>,
    matches: Option<HashSet<Uuid>>,
}

thread_local! {
    /// Bumped whenever the pointer moves to another row, so only the latest hover opens a field.
    static HOVER: Cell<(u64, Option<Uuid>)> = const { Cell::new((0, None)) };
    static OPEN: RefCell<Option<Open>> = const { RefCell::new(None) };
    /// The outline of the folder row the hover timer waits on.
    static PENDING: RefCell<Option<Retained<NSOutlineView>>> = const { RefCell::new(None) };
    static TARGET: RefCell<Option<Retained<SearchTarget>>> = const { RefCell::new(None) };
}

/// Rows the sidebar shows under `parent`: all of `children`, unless a search is narrowing the
/// folder `parent` sits in.
pub(crate) fn filter(tree: &TabTree, parent: &Parent, children: Vec<Uuid>) -> Vec<Uuid> {
    OPEN.with(|o| match &*o.borrow() {
        Some(Open { folder, matches: Some(m), .. }) => filter_children(tree, *folder, m, parent, children),
        _ => children,
    })
}

/// Inside the searched folder (at any depth), keeps the children that match or hold a match.
fn filter_children(
    tree: &TabTree,
    folder: Uuid,
    matches: &HashSet<Uuid>,
    parent: &Parent,
    children: Vec<Uuid>,
) -> Vec<Uuid> {
    let Parent::Folder { item_id } = parent else { return children };
    if !tree.subtree(folder).contains(item_id) {
        return children;
    }
    children
        .into_iter()
        .filter(|&c| tree.subtree(c).iter().any(|i| matches.contains(i)))
        .collect()
}

/// Mouse moves over the sidebar: start or cancel the hover timer, drop an unused field.
pub(super) fn on_event(event: &NSEvent) {
    if event.r#type() != NSEventType::MouseMoved {
        return;
    }
    let found = hit(event).and_then(|(b, h)| match h {
        Hit::Row { id, outline, .. } if b.controller.borrow().tree().item(id).is_some_and(|i| i.is_folder()) => {
            let delay = b.controller.borrow().prefs().folder_search_hover_ms;
            Some((id, outline, delay))
        }
        _ => None,
    });
    let (generation, hovered) = HOVER.with(Cell::get);
    if found.as_ref().map(|f| f.0) == hovered {
        return;
    }
    let generation = generation + 1;
    HOVER.with(|h| h.set((generation, found.as_ref().map(|f| f.0))));
    if found.as_ref().map(|f| f.0) != open_folder() && open_is_idle() {
        close();
    }
    let Some((folder, outline, delay)) = found else { return };
    if open_folder() == Some(folder) {
        return;
    }
    let when = DispatchTime::try_from(Duration::from_millis(delay)).unwrap_or(DispatchTime::NOW);
    PENDING.with(|p| *p.borrow_mut() = Some(outline));
    let _ = DispatchQueue::main().after(when, move || {
        let outline = PENDING.with(|p| p.borrow_mut().take());
        if let Some(outline) = outline
            && HOVER.with(Cell::get).0 == generation
            && open_is_idle()
        {
            show(outline, folder);
        }
    });
}

fn open_folder() -> Option<Uuid> {
    OPEN.with(|o| o.borrow().as_ref().map(|o| o.folder))
}

/// No search open, or one with nothing typed that isn't being typed in.
fn open_is_idle() -> bool {
    OPEN.with(|o| {
        o.borrow().as_ref().is_none_or(|o| {
            let editing = o.field.currentEditor().is_some();
            o.field.stringValue().length() == 0 && !editing
        })
    })
}

/// The folder's row index in `outline` now, or -1.
fn row_of(outline: &NSOutlineView, folder: Uuid) -> isize {
    (0..outline.numberOfRows())
        .find(|&r| {
            outline
                .itemAtRow(r)
                .and_then(|i| i.downcast::<NSString>().ok())
                .is_some_and(|s| s.to_string() == folder.to_string())
        })
        .unwrap_or(-1)
}

fn show(outline: Retained<NSOutlineView>, folder: Uuid) {
    close();
    let mtm = outline.mtm();
    let row = row_of(&outline, folder);
    let Some(b) = crate::features::window::browser() else { return };
    let title = b.controller.borrow().tree().item(folder).map(|i| i.display_title().to_string());
    let (Some(title), true) = (title, row >= 0) else { return };
    let rect = outline.rectOfRow(row);
    let x = rect.origin.x + rect.size.width * 0.4;
    let frame = NSRect::new(
        NSPoint::new(x, rect.origin.y + (rect.size.height - FIELD_HEIGHT) / 2.0),
        NSSize::new((rect.size.width - TRAILING - x).max(60.0), FIELD_HEIGHT),
    );
    let field = NSSearchField::initWithFrame(NSSearchField::alloc(mtm), frame);
    field.setPlaceholderString(Some(&NSString::from_str("Search")));
    field.setAccessibilityLabel(Some(&NSString::from_str(&format!("Search in {title}"))));
    field.setIdentifier(Some(&NSString::from_str(&folder.to_string())));
    field.setSendsSearchStringImmediately(true);
    field.setControlSize(objc2_app_kit::NSControlSize::Small);
    field.setFont(Some(&crate::context::Typography.font(onyx_core::fonts::Text::Caption, onyx_core::fonts::Weight::Regular)));
    // SAFETY: `SearchTarget` implements `search:` and lives for the whole app (thread-local).
    unsafe {
        field.setTarget(Some(&target(mtm)));
        field.setAction(Some(sel!(search:)));
    }
    outline.addSubview(&field);
    OPEN.with(|o| {
        *o.borrow_mut() = Some(Open { folder, field, outline, matches: None });
    });
}

/// Removes the field and shows every row again (also on a space switch).
pub(super) fn close() {
    let Some(open) = OPEN.with(|o| o.borrow_mut().take()) else { return };
    open.field.removeFromSuperview();
    if open.matches.is_some() {
        reload();
    }
}

fn reload() {
    if let Some(b) = crate::features::window::browser() {
        b.sidebar.reload();
    }
}

/// The field's text changed (Escape clears it).
fn search(text: String) {
    let Some(folder) = open_folder() else { return };
    if text.trim().is_empty() {
        close();
        return;
    }
    let Some(b) = crate::features::window::browser() else { return };
    let matches: HashSet<Uuid> = b.controller.borrow().search_folder(folder, &text).into_iter().collect();
    OPEN.with(|o| {
        if let Some(open) = o.borrow_mut().as_mut() {
            open.matches = Some(matches);
        }
    });
    // Matches only show inside an open folder.
    if !b.controller.borrow().device().open_folders.contains(&folder) {
        let _ = b.controller.borrow_mut().toggle_folder(folder);
    } else {
        b.sidebar.reload();
    }
    // The reload may have moved the folder's row (rows above it don't change, but be safe).
    OPEN.with(|o| {
        if let Some(open) = o.borrow().as_ref() {
            let row = row_of(&open.outline, folder);
            if row >= 0 {
                let rect = open.outline.rectOfRow(row);
                let mut f = open.field.frame();
                f.origin.y = rect.origin.y + (rect.size.height - FIELD_HEIGHT) / 2.0;
                open.field.setFrame(f);
            }
        }
    });
}

define_class!(
    /// Target of the folder search field.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxFolderSearchTarget"]
    struct SearchTarget;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for SearchTarget {}

    impl SearchTarget {
        #[unsafe(method(search:))]
        fn search_sender(&self, sender: Option<&AnyObject>) {
            let text = sender
                .and_then(|s| s.downcast_ref::<NSTextField>())
                .map(|f| f.stringValue().to_string())
                .unwrap_or_default();
            // Out of the action: the reload borrows the controller.
            DispatchQueue::main().exec_async(move || search(text));
        }
    }
);

fn target(mtm: MainThreadMarker) -> Retained<SearchTarget> {
    TARGET.with(|t| {
        t.borrow_mut()
            .get_or_insert_with(|| {
                // SAFETY: NSObject's `init`.
                unsafe { msg_send![SearchTarget::alloc(mtm), init] }
            })
            .clone()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_browser::Controller;
    use onyx_core::model::SidebarSection;
    use onyx_core::swift_codable::now;
    use url::Url;

    #[test]
    fn search_keeps_matches_and_the_folders_that_hold_them() {
        let mut c = Controller::new_private(now());
        let space = c.current_space();
        let tabs = Parent::Tabs { space_id: space };
        let folder = c.create_folder("Work", tabs.clone()).unwrap();
        let inner = c.create_folder("Deep", Parent::Folder { item_id: folder }).unwrap();
        let mut add = |title: &str, parent: Parent| {
            let url = Url::parse(&format!("https://{title}.example/")).unwrap();
            c.new_tab(url, title, SidebarSection::Tabs).unwrap();
            let id = c.selected().unwrap();
            c.move_item(id, parent, None).unwrap();
            id
        };
        let mail = add("mail", Parent::Folder { item_id: folder });
        let docs = add("docs", Parent::Folder { item_id: folder });
        let deep_mail = add("mailbox", Parent::Folder { item_id: inner });
        let outside = add("mail2", tabs.clone());
        let tree = c.tree();
        let matches: HashSet<Uuid> = tree.search_folder(folder, "mail").into_iter().collect();
        assert!(matches.contains(&mail) && matches.contains(&deep_mail) && !matches.contains(&docs));

        let kids = |p: &Parent| tree.children(p).iter().map(|i| i.id).collect::<Vec<_>>();
        let top = Parent::Folder { item_id: folder };
        let shown = filter_children(tree, folder, &matches, &top, kids(&top));
        assert!(shown.contains(&mail) && shown.contains(&inner) && !shown.contains(&docs));
        let deep = Parent::Folder { item_id: inner };
        assert_eq!(filter_children(tree, folder, &matches, &deep, kids(&deep)), vec![deep_mail]);
        // Rows outside the searched folder are untouched.
        assert!(filter_children(tree, folder, &matches, &tabs, kids(&tabs)).contains(&outside));
    }
}
