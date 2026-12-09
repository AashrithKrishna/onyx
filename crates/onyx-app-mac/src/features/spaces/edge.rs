//! Switching space by dragging a sidebar row to the sidebar's left or right edge (Zen's
//! `dnd-switch-padding`). Resting within `prefs.drag_switch_padding` of an edge for
//! `prefs.drag_switch_delay_ms` goes to the previous or next space; resting longer keeps going.
//! The switch is a plain space change, so the pager (step 5b) slides the sidebar for it as it
//! does for the keyboard, and no switch starts while the pager is moving.

use std::cell::Cell;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2_app_kit::NSEvent;
use objc2_foundation::NSPoint;

use crate::features::window::browser;

/// Which way a drag at `x` (sidebar coordinates) switches: `Some(false)` previous, `Some(true)`
/// next, `None` not near an edge. A sidebar too narrow for two edge zones never switches.
pub(super) fn edge_direction(x: f64, width: f64, padding: f64) -> Option<bool> {
    if padding <= 0.0 || width <= 2.0 * padding || !(0.0..=width).contains(&x) {
        return None;
    }
    if x < padding {
        Some(false)
    } else if x > width - padding {
        Some(true)
    } else {
        None
    }
}

thread_local! {
    /// The edge the drag rests at, and a generation bumped on every change of edge.
    static ZONE: Cell<(u64, Option<bool>)> = const { Cell::new((0, None)) };
}

/// The edge under `point` (window coordinates) in the front window's sidebar.
fn edge_at(point: NSPoint) -> Option<bool> {
    let b = browser()?;
    let view = b.sidebar.view();
    if view.isHiddenOrHasHiddenAncestor() {
        return None;
    }
    let p = view.convertPoint_fromView(point, None);
    let padding = b.controller.borrow().prefs().drag_switch_padding;
    edge_direction(p.x, view.bounds().size.width, padding)
}

/// A dragged row moved over the sidebar (the outline's drop validation calls this).
pub(crate) fn drag_over(point: NSPoint) {
    let dir = edge_at(point);
    let (generation, current) = ZONE.with(Cell::get);
    if dir == current {
        return;
    }
    let generation = generation + 1;
    ZONE.with(|z| z.set((generation, dir)));
    let Some(forward) = dir else { return };
    let Some(b) = browser() else { return };
    if b.controller.borrow().is_private() {
        return;
    }
    let delay = b.controller.borrow().prefs().drag_switch_delay_ms;
    let when = DispatchTime::try_from(Duration::from_millis(delay)).unwrap_or(DispatchTime::NOW);
    let _ = DispatchQueue::main().after(when, move || {
        if ZONE.with(Cell::get).0 != generation || crate::features::pager::is_moving() {
            return;
        }
        // Still dragging, still at that edge?
        let Some(b) = browser() else { return };
        let mouse = b.window.convertPointFromScreen(NSEvent::mouseLocation());
        if NSEvent::pressedMouseButtons() & 1 == 0 || edge_at(mouse) != Some(forward) {
            return;
        }
        // A menu or dialog running its own loop may hold the controller: skip this one, the next drag update re-arms.
        let Ok(mut c) = b.controller.try_borrow_mut() else { return };
        if let Err(e) = c.next_space(forward) {
            eprintln!("onyx: couldn't switch space: {e}");
        }
        drop(c);
        // Forget the edge: the next drag update there starts another wait.
        ZONE.with(|z| z.set((generation + 1, None)));
    });
}

#[cfg(test)]
mod tests {
    use super::edge_direction;

    #[test]
    fn edges_switch_and_the_middle_does_not() {
        assert_eq!(edge_direction(5.0, 200.0, 20.0), Some(false));
        assert_eq!(edge_direction(190.0, 200.0, 20.0), Some(true));
        assert_eq!(edge_direction(100.0, 200.0, 20.0), None);
        assert_eq!(edge_direction(20.0, 200.0, 20.0), None);
        // Outside the sidebar, a zero padding or a sidebar too narrow: never.
        assert_eq!(edge_direction(-3.0, 200.0, 20.0), None);
        assert_eq!(edge_direction(205.0, 200.0, 20.0), None);
        assert_eq!(edge_direction(5.0, 200.0, 0.0), None);
        assert_eq!(edge_direction(5.0, 30.0, 20.0), None);
    }
}
