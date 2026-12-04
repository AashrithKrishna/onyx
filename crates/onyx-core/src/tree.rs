//! Spaces and items with the rules that keep them a valid tree, ported from NookTabsCore's
//! `TabTree.swift` and `TabTree+Rows.swift`.

use crate::model::{Item, SpaceRecord};

/// Spaces and items. Every mutation returns the `Change` that undoes it.
#[derive(Clone, Debug, Default)]
pub struct TabTree {
    pub spaces: Vec<SpaceRecord>,
    pub items: Vec<Item>,
}

impl TabTree {
    pub const MAX_FOLDER_DEPTH: usize = 5;
}
