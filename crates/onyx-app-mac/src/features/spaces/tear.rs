//! Dragging a tab out of the window: let go over the desktop (outside every Onyx window, with
//! nothing accepting the drop) and the tab, with its live page, moves to a new window there.

use objc2_app_kit::NSDragOperation;
use objc2_foundation::{NSPoint, NSRect};

fn contains(r: NSRect, p: NSPoint) -> bool {
    p.x >= r.origin.x && p.x <= r.origin.x + r.size.width && p.y >= r.origin.y && p.y <= r.origin.y + r.size.height
}

/// Whether a drag that ended at `point` (screen coordinates) tears the tab off: nothing took it
/// (`accepted` false) and it ended outside every Onyx window (`frames`).
pub fn tears_off(point: NSPoint, accepted: bool, frames: &[NSRect]) -> bool {
    !accepted && !frames.iter().any(|f| contains(*f, point))
}

/// A sidebar drag of `ids` ended at `point`.
pub fn on_drag_end(source: &std::rc::Rc<crate::features::window::Browser>, ids: &[uuid::Uuid], point: NSPoint, operation: NSDragOperation) {
    let frames: Vec<NSRect> = crate::features::window::windows().iter().map(|w| w.window.frame()).collect();
    if ids.is_empty() || !tears_off(point, operation != NSDragOperation::None, &frames) {
        return;
    }
    let (window, ids) = (source.id, ids.to_vec());
    // Out of the drag's own callback: it closes tabs and opens a window.
    dispatch2::DispatchQueue::main().exec_async(move || {
        if let Some(b) = crate::features::window::find(window) {
            super::bar::move_tabs_to_new_window(&b, &ids, Some(point));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::NSSize;

    #[test]
    fn only_an_unaccepted_drop_outside_every_window_tears_off() {
        let a = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(100.0, 100.0));
        let b = NSRect::new(NSPoint::new(200.0, 0.0), NSSize::new(100.0, 100.0));
        assert!(tears_off(NSPoint::new(150.0, 50.0), false, &[a, b]));
        assert!(!tears_off(NSPoint::new(50.0, 50.0), false, &[a, b]), "inside a window");
        assert!(!tears_off(NSPoint::new(250.0, 50.0), false, &[a, b]), "over another Onyx window");
        assert!(!tears_off(NSPoint::new(150.0, 50.0), true, &[a, b]), "something took the drop");
    }
}
