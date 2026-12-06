//! The welcome tour and importing from other browsers: everything that needs no AppKit.
//! The app (`features/import_tour`) and the bundled page (`resources/welcome`) speak through
//! [`msg`]; reading other browsers goes through `onyx_importers`, read-only, never credentials.

pub mod extensions;
pub mod fda;
pub mod lessons;
pub mod msg;
pub mod nook;
pub mod presets;
pub mod service;
pub mod sources;
pub mod state;

pub use msg::{Inbound, Outbound};
pub use state::OnboardingState;
