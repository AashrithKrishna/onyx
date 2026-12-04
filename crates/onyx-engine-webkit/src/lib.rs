//! WKWebView adapter for the `onyx-engine` `PageView` trait.
#![cfg(target_os = "macos")]

mod delegate;
pub mod fonts;
pub mod image;
pub mod memory;
pub mod private;
mod script;
mod stores;
mod view;

pub use stores::{DataStores, StoreChoice};
pub use view::{InactivePolicy, Media, WebKitPage};
