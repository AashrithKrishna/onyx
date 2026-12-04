//! WKWebView adapter for the `onyx-engine` `PageView` trait.
#![cfg(target_os = "macos")]

mod delegate;
pub mod private;
mod stores;
mod view;

pub use stores::{DataStores, StoreChoice};
pub use view::WebKitPage;
