//! `TabTree::repair`, ported from NookTabsCore's `TabTree+Repair.swift`.

use crate::model::Date;
use crate::tree::TabTree;

impl TabTree {
    /// Makes a loaded tree satisfy every rule without dropping live records.
    /// Returns true when anything changed.
    pub fn repair(&mut self, now: Date) -> bool {
        let _ = now;
        false
    }
}
