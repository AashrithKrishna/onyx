//! The inline fill menu (an AppKit popover anchored to the field's rect) and the fill action:
//! fills only on a real user action, only into a frame whose security origin matches. Stub.

use crate::context::AppContext;

/// Runs the `FillPassword` action on the shown page. Stub: nothing handled yet.
pub fn fill(_cx: &AppContext) -> bool {
    false
}
