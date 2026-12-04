//! WKWebView adapter for the `onyx-engine` `PageView` trait.
#![cfg(target_os = "macos")]

mod delegate;
pub mod private;
mod view;

pub use view::WebKitPage;
