//! Command-bar data for Onyx: history, page text and read passages in SQLite, ranking, the
//! results learner, site search and the search-engine list. Pure Rust, no UI.

pub mod autofill;
pub mod db;
pub mod docs;
pub mod engines;
pub mod learner;
pub mod library;
pub mod media;
pub mod memory;
pub mod page_text;
pub mod ranker;
pub mod site_search;
pub mod suggest;
pub mod url_utils;

pub use autofill::HostStat;
pub use db::{HistoryDb, HistoryRow, ImportedVisit, RETENTION_DAYS, Visit};
pub use docs::DocMatch;
pub use engines::{CustomEngine, EngineList, SearchEngine, UserEngine, fill_template, search_sets};
pub use learner::LearnerScores;
pub use library::{
    ClearRange, HistoryQuery, HistorySort, When, group_by_day, group_by_site, local_midnight,
};
pub use media::{MediaItem, MediaKind};
pub use memory::{MemoryHit, MemoryQuery, Passage, jump_url, parse_query};
pub use page_text::{PAGE_TEXT_CAP, PageMatch};
pub use ranker::{
    Candidate, Group, GroupKind, Limits, RankInput, Ranked, Ranker, Ranking, SiteSearchState,
    Source, TopRow,
};
pub use site_search::{SiteSearchEntry, SiteSearchRegistry};
pub use suggest::{Fetch, FetchError, UreqFetch};
pub use url_utils::{allow_local_hosts_for_test, is_public_host};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("history database schema {found} is newer than this build understands ({supported})")]
    SchemaTooNew { found: i32, supported: i32 },
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
