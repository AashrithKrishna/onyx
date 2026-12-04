//! The back/forward list.

use url::Url;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackForwardEntry {
    pub url: Url,
    pub title: Option<String>,
}

pub trait PageHistory {
    /// Pages before the current one, nearest first.
    fn back_list(&self) -> Vec<BackForwardEntry>;
    /// Pages after the current one, nearest first.
    fn forward_list(&self) -> Vec<BackForwardEntry>;
    /// Moves `offset` steps (-1 is back one page). False when there is no such entry.
    fn go_to(&self, offset: i32) -> bool;
}
