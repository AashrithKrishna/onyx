//! Sidebar rows under the pointer, found by hit-testing so the sidebar itself needs no hooks:
//! middle-click (Zen's pinned-tab behaviour) and the folder search field.

use std::rc::Rc;

use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2_app_kit::{NSButton, NSEvent, NSEventType, NSOutlineView, NSUserInterfaceItemIdentification, NSView};
use objc2_foundation::NSString;
use onyx_browser::controller::sections::CloseOutcome;
use uuid::Uuid;

use crate::features::window::{Browser, windows};

/// The item a sidebar view stands for: an outline row's key, or a favourite tile's
/// `select:<id>` command.
pub(super) fn item_of_identifier(s: &str) -> Option<Uuid> {
    Uuid::parse_str(s.strip_prefix("select:").unwrap_or(s)).ok()
}

/// Where an item was found: a favourite tile, or a row of the sidebar's outline.
pub(super) enum Hit {
    Tile(Uuid),
    Row { id: Uuid, outline: Retained<NSOutlineView> },
}

impl Hit {
    pub(super) fn id(&self) -> Uuid {
        match self {
            Hit::Tile(id) | Hit::Row { id, .. } => *id,
        }
    }
}

/// The window the event happened in, and the item under the pointer there.
pub(super) fn hit(event: &NSEvent) -> Option<(Rc<Browser>, Hit)> {
    let mtm = objc2::MainThreadMarker::new()?;
    let window = event.window(mtm)?;
    let b = windows().into_iter().find(|b| std::ptr::eq(&*b.window, &*window))?;
    let content = window.contentView()?;
    let point = event.locationInWindow();
    // SAFETY: reading the content view's superview (the window's frame view) on the main thread.
    let frame_view = unsafe { content.superview() };
    let p = frame_view.map_or(point, |s| s.convertPoint_fromView(point, None));
    let mut view: Option<Retained<NSView>> = content.hitTest(p);
    while let Some(v) = view {
        if let Ok(outline) = v.clone().downcast::<NSOutlineView>() {
            let row = outline.rowAtPoint(outline.convertPoint_fromView(point, None));
            let key = (row >= 0).then(|| outline.itemAtRow(row)).flatten()?;
            let id = item_of_identifier(&key.downcast_ref::<NSString>()?.to_string())?;
            return Some((b, Hit::Row { id, outline }));
        }
        if let Some(tab) = v.downcast_ref::<crate::features::tab_strip::StripTab>() {
            return Some((b, Hit::Tile(tab.id())));
        }
        if let Some(button) = v.downcast_ref::<NSButton>()
            && let Some(id) = button.identifier().and_then(|i| {
                let i = i.to_string();
                i.starts_with("select:").then(|| item_of_identifier(&i)).flatten()
            })
        {
            return Some((b, Hit::Tile(id)));
        }
        // SAFETY: walking up a live view hierarchy on the main thread.
        view = unsafe { v.superview() };
    }
    None
}

/// Middle-click on a tab, pinned tab or favourite: `Controller::middle_click`. An unloaded pinned
/// tab closes, a loaded one unloads (Zen); the shown one follows the pinned close behaviour so
/// the page area never goes blank. Folders are left alone.
pub(super) fn on_event(event: &NSEvent) -> bool {
    if event.r#type() != NSEventType::OtherMouseUp || event.buttonNumber() != 2 {
        return false;
    }
    let Some((b, hit)) = hit(event) else { return false };
    let id = hit.id();
    if b.controller.borrow().tree().item(id).is_none_or(|i| i.is_folder()) {
        return false;
    }
    // Out of the event: the controller may be borrowed by whoever is drawing the sidebar.
    let window = b.id;
    DispatchQueue::main().exec_async(move || {
        let Some(b) = crate::features::window::find(window) else { return };
        let unloaded = b.pages.borrow().get(id).is_none();
        let selected = b.controller.borrow().selected() == Some(id);
        let mut outcomes = b.controller.borrow_mut().middle_click(id, unloaded);
        if selected && matches!(outcomes.as_slice(), [CloseOutcome::Unload(_)]) {
            outcomes = b.controller.borrow_mut().close_with_shortcut(id, unloaded);
        }
        b.perform_close_outcomes(outcomes);
    });
    true
}

#[cfg(test)]
mod tests {
    use super::item_of_identifier;
    use uuid::Uuid;

    #[test]
    fn rows_and_tiles_name_their_item() {
        let id = Uuid::new_v4();
        assert_eq!(item_of_identifier(&id.to_string()), Some(id));
        assert_eq!(item_of_identifier(&format!("select:{id}")), Some(id));
        assert_eq!(item_of_identifier("pinned"), None);
        assert_eq!(item_of_identifier(&format!("space:{id}")), None);
    }
}
