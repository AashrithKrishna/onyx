//! Browser extensions for Onyx on macOS: one `WKWebExtensionController` per data store, a
//! shared install registry, Chrome Web Store installs, the compatibility shim, native
//! messaging with a code-signing check, and Bitwarden's Touch ID unlock.
#![cfg(target_os = "macos")]

pub mod biometric;
pub mod compat;
pub mod controllers;
pub mod crx;
pub mod native;
pub mod platform;
pub mod port;
pub mod registry;
pub mod unpack;
pub mod webstore;

use std::fmt;

#[derive(Debug)]
pub enum ExtensionError {
    InvalidId,
    BadCrx(&'static str),
    Unpack(String),
    Io(std::io::Error),
    Download(String),
    Manifest(String),
}

impl fmt::Display for ExtensionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidId => write!(f, "not a Chrome Web Store extension ID"),
            Self::BadCrx(why) => write!(f, "bad CRX file: {why}"),
            Self::Unpack(why) => write!(f, "couldn't unpack the extension: {why}"),
            Self::Io(e) => write!(f, "{e}"),
            Self::Download(why) => write!(f, "download failed: {why}"),
            Self::Manifest(why) => write!(f, "bad manifest: {why}"),
        }
    }
}

impl std::error::Error for ExtensionError {}

impl From<std::io::Error> for ExtensionError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}
