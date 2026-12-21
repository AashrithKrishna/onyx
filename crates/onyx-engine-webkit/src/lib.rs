//! WKWebView adapter for the `onyx-engine` `PageView` trait.
#![cfg(target_os = "macos")]

pub mod blocking;
pub mod caps;
mod challenge;
mod delegate;
mod download;
pub mod extra_menu;
mod extras;
pub mod fonts;
pub mod frames;
mod gestures;
pub mod image;
pub mod inspector;
mod link_router;
pub mod local_page;
pub mod memory;
mod menu;
mod policy;
mod popup;
pub mod private;
mod reply;
mod script;
mod site_name;
mod stores;
mod ui_delegate;
mod view;

pub use blocking::RuleLists;
pub use caps::download_progress::{
    begin_custom as begin_custom_download, cancel_download, end_custom as end_custom_download,
    progress_custom as progress_custom_download, set_download_observer,
};
pub use caps::scripts::{ScriptWorld, TweakScripts, UserScriptSpec};
pub use extras::Capture;
pub use frames::{FrameMessage, FrameOrigin, JsArg, OriginSource, frame_origin};
pub use popup::{Popup, take_popup};
pub use stores::{DataStores, StoreChoice, delete_new_stores_at_exit};
pub use view::{InactivePolicy, Media, WebKitPage};
