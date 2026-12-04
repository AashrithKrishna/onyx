//! onyx-browser: the app's brain. It holds the tab tree, device state and undo stack, and
//! brings in Nook's tabs on first launch.
pub mod controller;
pub mod import_nook;
pub mod prefs;

pub use controller::sections::CloseOutcome;
pub use controller::spaces::stores_to_remove;
pub use controller::{Controller, Event};
pub use import_nook::ImportResult;
pub use prefs::{PinnedClose, PrefKeys, Prefs};
