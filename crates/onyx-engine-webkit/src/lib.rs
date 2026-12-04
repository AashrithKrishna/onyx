//! WKWebView adapter for the `onyx-engine` `PageView` trait.
#![cfg(target_os = "macos")]

mod delegate;
pub mod image;
pub mod memory;
pub mod private;
mod script;
mod view;

pub use view::{InactivePolicy, Media, WebKitPage};
