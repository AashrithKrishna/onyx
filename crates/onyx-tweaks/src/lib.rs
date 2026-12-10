//! Boosts, Zap, site routing and per-site tweaks. Pure Rust: the app injects what
//! [`tweaks_for`] returns.
pub mod boost;
pub mod bundle;
pub mod keys;
pub mod lighter;
pub mod resources;
pub mod routing;
pub mod sites;
pub mod sponsorblock;
pub mod store;
pub mod tweakset;

pub use boost::{Boost, BoostError, TextCase, boost_to_css, boost_to_script};
pub use routing::{MOST_RECENT, MatchKind, RoutingRule, RoutingTable};
pub use tweakset::{Injection, TweakSet, TweakSettings, tweaks_for};
