//! The tab layout picker and the horizontal tab strip it adds: "Vertical sidebar" (today's),
//! "Horizontal tabs" (a strip along the top, sidebar hidden) and "Both" (the strip plus a
//! sidebar without the loose tab list). `layout.tabs` holds the choice; the window applies it
//! live (`window/layout.rs`). The strip itself is owned by the sidebar, so every reload of
//! the sidebar reloads it too.

mod picker;
mod strip;
mod tab;

pub use strip::{STRIP_HEIGHT, TabStrip};
pub use tab::StripTab;

pub(crate) use picker::body as settings_body;

use crate::features::Feature;

pub struct TabLayouts;

pub static FEATURE: TabLayouts = TabLayouts;

impl Feature for TabLayouts {}
