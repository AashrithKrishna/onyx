//! The Settings Privacy page's cached-data table: the cookie view's widget in cache mode.

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::NSView;

use super::cookie_view::{Mode, body};

pub fn view(mtm: MainThreadMarker) -> Retained<NSView> {
    body(mtm, Mode::Cache)
}
