//! Onyx's ad blocker: filter lists to WKContentRuleList JSON, a cosmetic-only engine,
//! and navigation-time helpers. Pure Rust; the app compiles and injects the results.
//!
//! Ported from Nook's NookBlocker package and its adblock-rust FFI, without the FFI.

mod compile;
mod cosmetic;
mod manager;
mod oauth;
mod params;
mod preprocess;
mod script;
mod urlskip;

pub use compile::{
    CHUNK_SIZE, ChunkStats, Compiled, compile_rule_lists, rules_sha, write_rule_chunks,
};
pub use cosmetic::CosmeticEngine;
pub use manager::{
    CompiledFiles, DISABLED_FILE, Fetch, FilterListManager, ListSource, ListStatus, Response,
    UpdateReport, UreqFetcher, can_disable, default_sources, removals_source, set_disabled,
    update_interval,
};
pub use oauth::{allowlist_covering, is_oauth_flow, is_oauth_popup};
pub use params::{TrackingParamStripper, strip_tracking_params};
pub use preprocess::{apply_removals, preprocess, removal_lines};
pub use script::{CONFIG_MARKER, SCRIPTLET_RESOURCES, page_script};
pub use urlskip::{UrlSkipper, skip_redirect};

/// Errors from this crate.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("cached data is not valid")]
    BadCache,
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("fetch failed: {0}")]
    Fetch(String),
}

/// One filter list's text. `trusted` lists may invoke uBO's `trusted-*` scriptlets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterList {
    pub name: String,
    pub text: String,
    pub trusted: bool,
}

/// The bundled copies, keyed by the file name a download is stored under.
pub(crate) const BUNDLED: [(&str, &str, &str, bool); 4] = [
    (
        "EasyList",
        "easylist.txt",
        include_str!("../resources/easylist.txt"),
        false,
    ),
    (
        "EasyPrivacy",
        "easyprivacy.txt",
        include_str!("../resources/easyprivacy.txt"),
        false,
    ),
    (
        "AdGuard URL Tracking Protection",
        "adguard-url-tracking.txt",
        include_str!("../resources/adguard-url-tracking.txt"),
        false,
    ),
    (
        "Nook filters",
        "nook-filters-default.txt",
        include_str!("../resources/nook-filters-default.txt"),
        true,
    ),
];

pub(crate) const BUNDLED_REMOVALS: &str = include_str!("../resources/nook-filter-removals.list");

/// The lists shipped in the binary, preprocessed and with the bundled removals applied.
pub fn bundled_lists() -> Vec<FilterList> {
    let removals = removal_lines(BUNDLED_REMOVALS);
    BUNDLED
        .iter()
        .map(|(name, _, text, trusted)| FilterList {
            name: (*name).to_owned(),
            text: apply_removals(&preprocess(text), &removals),
            trusted: *trusted,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_lists_load() {
        let lists = bundled_lists();
        assert_eq!(lists.len(), 4);
        assert!(lists.iter().all(|l| l.text.lines().count() > 100));
        let trusted: Vec<_> = lists
            .iter()
            .filter(|l| l.trusted)
            .map(|l| &l.name)
            .collect();
        assert_eq!(trusted, ["Nook filters"]);
    }
}
