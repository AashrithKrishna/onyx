//! onyx-browser: the app's brain. It holds the tab tree, device state and undo stack, and
//! brings in Nook's tabs on first launch.
pub mod bar;
pub mod commands;
pub mod controller;
pub mod favicons;
pub mod import_nook;
pub mod sleeper;
pub mod memory;
pub mod recorder;
pub mod runtime;
pub mod switcher;
pub mod tint;

pub use controller::{Controller, Event};
pub use import_nook::ImportResult;
