//! onyx-browser: the app's brain. It holds the tab tree, device state and undo stack, and
//! brings in Nook's tabs on first launch.
pub mod bar;
pub mod click;
pub mod commands;
pub mod compact;
pub mod controller;
pub mod coordinator;
pub mod dupes;
pub mod favicons;
pub mod habits;
pub mod impatience;
pub mod import_nook;
pub mod intent;
pub mod little;
pub mod memory;
pub mod prefs;
pub mod recorder;
pub mod runtime;
pub mod sleeper;
pub mod split;
pub mod switcher;
pub mod tabsim;
pub mod tint;
pub mod usage_trace;
pub mod windows;

pub use controller::sections::CloseOutcome;
pub use controller::spaces::stores_to_remove;
pub use controller::{Controller, Event};
pub use import_nook::ImportResult;
pub use prefs::{PinnedClose, PrefKeys, Prefs};
