//! Auto-import from other browsers (technical plan §6). Readers produce an [`ImportBundle`];
//! [`convert::merge_into`] puts it into a `TabTree`. Pure Rust, read-only, no credentials.

pub mod arc;
pub mod chromium;
pub mod convert;
pub mod detect;
pub mod dia;
pub mod dry_run;
pub mod firefox;
pub mod guard;
pub mod model;
pub mod mozlz4;
pub mod orion;
pub mod safari;

pub use model::*;

#[cfg(test)]
mod tests;
