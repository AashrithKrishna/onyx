//! onyx-security: every security and blocking decision the app makes, with no platform code.
//! The navigation policy, site permissions and prompt control, certificate exceptions and HSTS,
//! download naming and danger checks, and the ad blocker's active-rules pointer and refresh.

pub mod blocking;
pub mod certs;
pub mod downloads;
pub mod keys;
pub mod nav;
pub mod permissions;
