//! Split view layout tree, ported from Zen's `ZenViewSplitter.mjs` (tag 1.25b).
//!
//! A group holds 2 to 4 tabs. Its layout is a tree of row/column nodes whose children carry
//! `size_in_parent` percentages (summing to 100 in each node). The tree owns its children and
//! has no parent pointers: operations walk from the root with a path of child indices.
//! Rects here are y-down (the app flips them to AppKit's y-up).

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::swift_codable::uuid_upper;

/// Zen's `MAX_TABS`.
pub const MAX_PANES: usize = 4;
/// Zen's `min-resize-width`: a percentage of the parent node.
pub const MIN_PERCENT: f64 = 7.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    /// Children left to right.
    Row,
    /// Children top to bottom.
    Column,
}

/// Zen's `storeDataForSessionStore` node shape.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum SplitNode {
    #[serde(rename = "leaf")]
    Leaf {
        #[serde(rename = "tabId", with = "uuid_upper")]
        tab: Uuid,
        #[serde(rename = "sizeInParent")]
        size: f64,
    },
    #[serde(rename = "splitter")]
    Split {
        direction: Direction,
        #[serde(rename = "sizeInParent")]
        size: f64,
        children: Vec<SplitNode>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum GridType {
    #[serde(rename = "grid")]
    Grid,
    #[serde(rename = "vsep")]
    Vertical,
    #[serde(rename = "hsep")]
    Horizontal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Side {
    fn direction(self) -> Direction {
        match self {
            Side::Left | Side::Right => Direction::Row,
            Side::Top | Side::Bottom => Direction::Column,
        }
    }
    fn before(self) -> bool {
        matches!(self, Side::Left | Side::Top)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitError {
    Full,
    AlreadyIn,
    Missing,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn new(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Handle {
    /// The node whose children this handle separates.
    pub path: Vec<usize>,
    /// The gap between child `index` and `index + 1`.
    pub index: usize,
    /// The whole gap.
    pub rect: Rect,
    /// A left/right drag.
    pub vertical: bool,
    /// The size of the child before the handle, for VoiceOver.
    pub percent: f64,
    /// The size of the child after the handle.
    pub after: f64,
    /// The node's length along the drag axis, gaps excluded: 100 percent in points.
    pub span: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub panes: Vec<(Uuid, Rect)>,
    pub handles: Vec<Handle>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SplitGroup {
    #[serde(with = "uuid_upper")]
    pub id: Uuid,
    #[serde(rename = "gridType")]
    pub grid: GridType,
    #[serde(rename = "layoutTree")]
    pub layout: SplitNode,
}

impl SplitNode {
    pub fn size(&self) -> f64 {
        match self {
            SplitNode::Leaf { size, .. } | SplitNode::Split { size, .. } => *size,
        }
    }
    fn set_size(&mut self, s: f64) {
        match self {
            SplitNode::Leaf { size, .. } | SplitNode::Split { size, .. } => *size = s,
        }
    }
    fn leaf(tab: Uuid, size: f64) -> SplitNode {
        SplitNode::Leaf { tab, size }
    }
    fn collect(&self, out: &mut Vec<Uuid>) {
        match self {
            SplitNode::Leaf { tab, .. } => out.push(*tab),
            SplitNode::Split { children, .. } => children.iter().for_each(|c| c.collect(out)),
        }
    }
    fn path_of(&self, tab: Uuid) -> Option<Vec<usize>> {
        match self {
            SplitNode::Leaf { tab: t, .. } => (*t == tab).then(Vec::new),
            SplitNode::Split { children, .. } => children.iter().enumerate().find_map(|(i, c)| {
                c.path_of(tab).map(|mut p| {
                    p.insert(0, i);
                    p
                })
            }),
        }
    }
    fn at_mut(&mut self, path: &[usize]) -> Option<&mut SplitNode> {
        match path.split_first() {
            None => Some(self),
            Some((&i, rest)) => match self {
                SplitNode::Split { children, .. } => children.get_mut(i)?.at_mut(rest),
                SplitNode::Leaf { .. } => None,
            },
        }
    }
    /// Drops leaves `keep` refuses; false when this node itself goes.
    fn retain(&mut self, keep: &mut dyn FnMut(Uuid) -> bool) -> bool {
        match self {
            SplitNode::Leaf { tab, .. } => keep(*tab),
            SplitNode::Split { children, .. } => {
                children.retain_mut(|c| c.retain(keep));
                !children.is_empty()
            }
        }
    }
    /// Every node's children share it equally.
    fn equalise(&mut self) {
        if let SplitNode::Split { children, .. } = self {
            let n = children.len() as f64;
            for c in children.iter_mut() {
                c.set_size(100.0 / n);
                c.equalise();
            }
        }
    }
    /// Zen's cleanup after `removeNode`, applied to the whole subtree: sizes valid, a node with
    /// one child gives its place to that child, a child with its parent's direction is flattened.
    fn normalize(&mut self) {
        let SplitNode::Split {
            direction,
            children,
            ..
        } = self
        else {
            return;
        };
        children.iter_mut().for_each(SplitNode::normalize);
        renormalise(children);
        for c in children.iter_mut() {
            if let SplitNode::Split {
                children: gc, size, ..
            } = c
                && gc.len() == 1
            {
                let size = *size;
                let mut only = gc.remove(0);
                only.set_size(size);
                *c = only;
            }
        }
        let mut flat = Vec::with_capacity(children.len());
        for c in children.drain(..) {
            match c {
                SplitNode::Split {
                    direction: d,
                    size,
                    children: gc,
                } if d == *direction => {
                    for mut g in gc {
                        g.set_size(g.size() * size / 100.0);
                        flat.push(g);
                    }
                }
                other => flat.push(other),
            }
        }
        *children = flat;
        renormalise(children);
    }
}

/// Sizes sum to 100, each at least `MIN_PERCENT`; non-finite or non-positive sizes count as 0,
/// and a node whose sizes are all 0 gets equal sizes.
fn renormalise(children: &mut [SplitNode]) {
    if children.is_empty() {
        return;
    }
    let clean = |s: f64| if s.is_finite() && s > 0.0 { s } else { 0.0 };
    let sum: f64 = children.iter().map(|c| clean(c.size())).sum();
    let n = children.len() as f64;
    for c in children.iter_mut() {
        let s = if sum > 0.0 {
            clean(c.size()) * 100.0 / sum
        } else {
            100.0 / n
        };
        c.set_size(s);
    }
    // Lift small children to the minimum, taking it from the others in proportion to their
    // room above it. Up to 4 children always fit (4 × 7 < 100).
    let deficit: f64 = children
        .iter()
        .map(|c| (MIN_PERCENT - c.size()).max(0.0))
        .sum();
    if deficit > 0.0 && n * MIN_PERCENT < 100.0 {
        let spare: f64 = children
            .iter()
            .map(|c| (c.size() - MIN_PERCENT).max(0.0))
            .sum();
        let keep = 1.0 - deficit / spare;
        for c in children.iter_mut() {
            let s = c.size();
            c.set_size(if s <= MIN_PERCENT {
                MIN_PERCENT
            } else {
                MIN_PERCENT + (s - MIN_PERCENT) * keep
            });
        }
    }
}

/// Zen's `calculateLayoutTree`.
fn build(tabs: &[Uuid], grid: GridType) -> SplitNode {
    let n = tabs.len();
    let equal = |direction| SplitNode::Split {
        direction,
        size: 100.0,
        children: tabs
            .iter()
            .map(|&t| SplitNode::leaf(t, 100.0 / n as f64))
            .collect(),
    };
    match grid {
        GridType::Vertical => equal(Direction::Row),
        GridType::Horizontal => equal(Direction::Column),
        GridType::Grid if n <= 2 => equal(Direction::Row),
        GridType::Grid => {
            let width = 100.0 / n.div_ceil(2) as f64;
            let mut children: Vec<SplitNode> = tabs
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| SplitNode::Split {
                    direction: Direction::Column,
                    size: width,
                    children: vec![
                        SplitNode::leaf(pair[0], 50.0),
                        SplitNode::leaf(pair[1], 50.0),
                    ],
                })
                .collect();
            if n % 2 == 1 {
                children.push(SplitNode::leaf(tabs[n - 1], width));
            }
            SplitNode::Split {
                direction: Direction::Row,
                size: 100.0,
                children,
            }
        }
    }
}

impl SplitGroup {
    pub fn new(tabs: &[Uuid], grid: GridType) -> Option<SplitGroup> {
        if !(2..=MAX_PANES).contains(&tabs.len()) {
            return None;
        }
        Some(SplitGroup {
            id: Uuid::new_v4(),
            grid,
            layout: build(tabs, grid),
        })
    }

    /// Depth first: left to right, top to bottom.
    pub fn tabs(&self) -> Vec<Uuid> {
        let mut out = Vec::new();
        self.layout.collect(&mut out);
        out
    }

    pub fn contains(&self, tab: Uuid) -> bool {
        self.layout.path_of(tab).is_some()
    }

    fn tidy(&mut self) {
        self.layout.normalize();
        while let SplitNode::Split { children, .. } = &mut self.layout
            && children.len() == 1
        {
            self.layout = children.remove(0);
        }
        self.layout.set_size(100.0);
    }

    fn drop_tab(&mut self, tab: Uuid) {
        if self.layout.retain(&mut |t| t != tab) {
            self.tidy();
        } else {
            self.layout = SplitNode::Split {
                direction: Direction::Row,
                size: 100.0,
                children: Vec::new(),
            };
        }
    }

    /// Zen's `removeNode`. True while the group still holds 2 or more tabs.
    pub fn remove(&mut self, tab: Uuid) -> bool {
        self.drop_tab(tab);
        self.tabs().len() >= 2
    }

    /// `target = None` wraps the whole layout (a drop on a side of the panel); `Some(t)` splits
    /// that leaf, the new leaf taking half of it.
    pub fn insert(
        &mut self,
        tab: Uuid,
        target: Option<Uuid>,
        side: Side,
    ) -> Result<(), SplitError> {
        if self.contains(tab) {
            return Err(SplitError::AlreadyIn);
        }
        if self.tabs().len() >= MAX_PANES {
            return Err(SplitError::Full);
        }
        let path = match target {
            Some(t) => self.layout.path_of(t).ok_or(SplitError::Missing)?,
            None => Vec::new(),
        };
        let node = self.layout.at_mut(&path).ok_or(SplitError::Missing)?;
        let size = node.size();
        let old = std::mem::replace(node, SplitNode::leaf(tab, 0.0));
        let new = SplitNode::leaf(tab, 50.0);
        let mut children = vec![old, new];
        children[0].set_size(50.0);
        if side.before() {
            children.swap(0, 1);
        }
        *node = SplitNode::Split {
            direction: side.direction(),
            size,
            children,
        };
        self.tidy();
        // A new pane joins as an equal, not as half of what it split.
        self.layout.equalise();
        Ok(())
    }

    /// Rearrange: remove then insert next to `target`.
    pub fn move_tab(&mut self, tab: Uuid, target: Uuid, side: Side) -> Result<(), SplitError> {
        if !self.contains(tab) || !self.contains(target) {
            return Err(SplitError::Missing);
        }
        if tab == target {
            return Ok(());
        }
        self.drop_tab(tab);
        self.insert(tab, Some(target), side)
    }

    /// Rebuilds the layout from `tabs()` order.
    pub fn set_grid(&mut self, grid: GridType) {
        self.grid = grid;
        self.layout = build(&self.tabs(), grid);
    }

    /// Zen's `handleSplitterMouseDown` maths. `delta_percent` > 0 moves the handle right/down:
    /// children after it shrink one by one (nearest first) down to `MIN_PERCENT`, and the child
    /// before it grows by what they gave; < 0 is the mirror.
    pub fn resize(&mut self, path: &[usize], handle: usize, delta_percent: f64) {
        let Some(SplitNode::Split { children, .. }) = self.layout.at_mut(path) else {
            return;
        };
        if handle + 1 >= children.len() || !delta_percent.is_finite() {
            return;
        }
        let (grow, shrink): (usize, Vec<usize>) = if delta_percent > 0.0 {
            (handle, (handle + 1..children.len()).collect())
        } else {
            (handle + 1, (0..=handle).rev().collect())
        };
        let mut want = delta_percent.abs();
        let mut taken = 0.0;
        for i in shrink {
            let size = children[i].size();
            let give = (size - MIN_PERCENT).max(0.0).min(want);
            children[i].set_size(size - give);
            want -= give;
            taken += give;
        }
        let g = &mut children[grow];
        g.set_size(g.size() + taken);
    }

    /// Pane and handle rects for `bounds` (y-down) with `gap` between panes.
    pub fn frames(&self, bounds: Rect, gap: f64) -> Layout {
        let mut out = Layout::default();
        let mut path = Vec::new();
        frames_of(&self.layout, bounds, gap, &mut path, &mut out);
        out
    }

    /// Fixes state read from disk. True when the group is still valid (2 or more live tabs).
    pub fn repair(&mut self, live: &dyn Fn(Uuid) -> bool) -> bool {
        let mut seen = Vec::new();
        let keep = self.layout.retain(&mut |t| {
            let ok = live(t) && !seen.contains(&t) && seen.len() < MAX_PANES;
            if ok {
                seen.push(t);
            }
            ok
        });
        if !keep {
            return false;
        }
        self.tidy();
        self.tabs().len() >= 2
    }
}

fn frames_of(node: &SplitNode, r: Rect, gap: f64, path: &mut Vec<usize>, out: &mut Layout) {
    let (direction, children) = match node {
        SplitNode::Leaf { tab, .. } => {
            out.panes.push((*tab, r));
            return;
        }
        SplitNode::Split {
            direction,
            children,
            ..
        } => (*direction, children),
    };
    let n = children.len();
    if n == 0 {
        return;
    }
    let row = direction == Direction::Row;
    let (start, extent) = if row { (r.x, r.w) } else { (r.y, r.h) };
    let end = start + extent;
    let available = (extent - gap * (n - 1) as f64).max(0.0);
    let mut cursor = start;
    for (i, child) in children.iter().enumerate() {
        let len = if i + 1 == n {
            end - cursor
        } else {
            available * child.size() / 100.0
        };
        let cr = if row {
            Rect::new(cursor, r.y, len, r.h)
        } else {
            Rect::new(r.x, cursor, r.w, len)
        };
        path.push(i);
        frames_of(child, cr, gap, path, out);
        path.pop();
        cursor += len;
        if i + 1 < n {
            let gr = if row {
                Rect::new(cursor, r.y, gap, r.h)
            } else {
                Rect::new(r.x, cursor, r.w, gap)
            };
            out.handles.push(Handle {
                path: path.clone(),
                index: i,
                rect: gr,
                vertical: row,
                percent: child.size(),
                after: children[i + 1].size(),
                span: available,
            });
            cursor += gap;
        }
    }
}

/// Zen's `_calculateDropSide`: the nearest edge within a quarter of the width (left/right) or
/// height (top/bottom); `None` in the middle or outside `bounds`.
pub fn drop_side(bounds: Rect, x: f64, y: f64) -> Option<Side> {
    if !bounds.contains(x, y) {
        return None;
    }
    let qw = bounds.w / 4.0;
    let qh = bounds.h / 4.0;
    [
        (Side::Left, x - bounds.x, qw),
        (Side::Right, bounds.x + bounds.w - x, qw),
        (Side::Top, y - bounds.y, qh),
        (Side::Bottom, bounds.y + bounds.h - y, qh),
    ]
    .into_iter()
    .filter(|&(_, d, q)| d < q)
    .min_by(|a, b| a.1.total_cmp(&b.1))
    .map(|(s, _, _)| s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn ids(n: usize) -> Vec<Uuid> {
        (1..=n as u128).map(Uuid::from_u128).collect()
    }

    fn sizes(node: &SplitNode) -> Vec<f64> {
        match node {
            SplitNode::Split { children, .. } => children.iter().map(SplitNode::size).collect(),
            SplitNode::Leaf { .. } => vec![],
        }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    fn assert_sizes(node: &SplitNode, want: &[f64]) {
        let got = sizes(node);
        assert_eq!(got.len(), want.len(), "{got:?} vs {want:?}");
        for (g, w) in got.iter().zip(want) {
            assert!(close(*g, *w), "{got:?} vs {want:?}");
        }
    }

    /// Every node's children sum to 100 and are at least the minimum; no single-child nodes;
    /// no child has its parent's direction.
    fn valid(node: &SplitNode) -> bool {
        match node {
            SplitNode::Leaf { .. } => true,
            SplitNode::Split {
                direction,
                children,
                ..
            } => {
                children.len() >= 2
                    && close(children.iter().map(SplitNode::size).sum(), 100.0)
                    && children.iter().all(|c| c.size() >= MIN_PERCENT - 1e-9)
                    && children.iter().all(
                        |c| !matches!(c, SplitNode::Split { direction: d, .. } if d == direction),
                    )
                    && children.iter().all(valid)
            }
        }
    }

    #[test]
    fn two_tabs_grid_is_one_row_of_halves() {
        let g = SplitGroup::new(&ids(2), GridType::Grid).unwrap();
        assert!(matches!(
            g.layout,
            SplitNode::Split {
                direction: Direction::Row,
                ..
            }
        ));
        assert_sizes(&g.layout, &[50.0, 50.0]);
    }

    #[test]
    fn three_tabs_grid_is_column_pair_plus_full_leaf() {
        let t = ids(3);
        let g = SplitGroup::new(&t, GridType::Grid).unwrap();
        let SplitNode::Split {
            direction: Direction::Row,
            children,
            ..
        } = &g.layout
        else {
            panic!()
        };
        assert_sizes(&g.layout, &[50.0, 50.0]);
        assert!(matches!(
            children[0],
            SplitNode::Split {
                direction: Direction::Column,
                ..
            }
        ));
        assert_sizes(&children[0], &[50.0, 50.0]);
        assert_eq!(children[1], SplitNode::leaf(t[2], 50.0));
        assert_eq!(g.tabs(), t);
    }

    #[test]
    fn four_tabs_grid_is_two_columns_of_two() {
        let t = ids(4);
        let g = SplitGroup::new(&t, GridType::Grid).unwrap();
        let SplitNode::Split { children, .. } = &g.layout else {
            panic!()
        };
        assert_eq!(children.len(), 2);
        for c in children {
            assert_sizes(c, &[50.0, 50.0]);
        }
        assert_eq!(g.tabs(), t);
    }

    #[test]
    fn vertical_and_horizontal_are_single_nodes_of_equal_parts() {
        let v = SplitGroup::new(&ids(4), GridType::Vertical).unwrap();
        assert!(matches!(
            v.layout,
            SplitNode::Split {
                direction: Direction::Row,
                ..
            }
        ));
        assert_sizes(&v.layout, &[25.0; 4]);
        let h = SplitGroup::new(&ids(3), GridType::Horizontal).unwrap();
        assert!(matches!(
            h.layout,
            SplitNode::Split {
                direction: Direction::Column,
                ..
            }
        ));
        assert_sizes(&h.layout, &[100.0 / 3.0; 3]);
    }

    #[test]
    fn one_or_five_tabs_make_no_group() {
        assert!(SplitGroup::new(&ids(1), GridType::Grid).is_none());
        assert!(SplitGroup::new(&ids(5), GridType::Vertical).is_none());
    }

    #[test]
    fn remove_collapses_single_child_node() {
        let t = ids(3);
        let mut g = SplitGroup::new(&t, GridType::Grid).unwrap();
        assert!(g.remove(t[0]));
        assert_eq!(
            g.layout,
            SplitNode::Split {
                direction: Direction::Row,
                size: 100.0,
                children: vec![SplitNode::leaf(t[1], 50.0), SplitNode::leaf(t[2], 50.0)],
            }
        );
    }

    #[test]
    fn remove_flattens_same_direction_child() {
        // Row[ Column[ a, Row[b, c] ], d ]: removing d makes the column the root; removing a
        // then leaves Column[ Row[b, c] ] → Row[b, c].
        let t = ids(4);
        let mut g = SplitGroup {
            id: Uuid::nil(),
            grid: GridType::Grid,
            layout: SplitNode::Split {
                direction: Direction::Row,
                size: 100.0,
                children: vec![
                    SplitNode::Split {
                        direction: Direction::Column,
                        size: 50.0,
                        children: vec![
                            SplitNode::leaf(t[0], 50.0),
                            SplitNode::Split {
                                direction: Direction::Row,
                                size: 50.0,
                                children: vec![
                                    SplitNode::leaf(t[1], 50.0),
                                    SplitNode::leaf(t[2], 50.0),
                                ],
                            },
                        ],
                    },
                    SplitNode::leaf(t[3], 50.0),
                ],
            },
        };
        // Removing a: the column has one child, a Row, which then sits in a Row: flattened.
        assert!(g.remove(t[0]));
        assert_eq!(
            g.layout,
            SplitNode::Split {
                direction: Direction::Row,
                size: 100.0,
                children: vec![
                    SplitNode::leaf(t[1], 25.0),
                    SplitNode::leaf(t[2], 25.0),
                    SplitNode::leaf(t[3], 50.0),
                ],
            }
        );
    }

    #[test]
    fn remove_to_one_tab_ends_group() {
        let t = ids(2);
        let mut g = SplitGroup::new(&t, GridType::Vertical).unwrap();
        assert!(!g.remove(t[0]));
    }

    #[test]
    fn remove_renormalises_siblings() {
        let t = ids(3);
        let mut g = SplitGroup::new(&t, GridType::Vertical).unwrap();
        g.resize(&[], 0, 10.0); // ≈ [43.3, 23.3, 33.3]
        let before = sizes(&g.layout);
        assert!(g.remove(t[2]));
        let scale = 100.0 / (100.0 - before[2]);
        assert_sizes(&g.layout, &[before[0] * scale, before[1] * scale]);
    }

    #[test]
    fn insert_on_side_of_leaf_splits_it_in_half() {
        let t = ids(3);
        let mut g = SplitGroup::new(&t[..2], GridType::Vertical).unwrap();
        g.insert(t[2], Some(t[1]), Side::Bottom).unwrap();
        let SplitNode::Split { children, .. } = &g.layout else {
            panic!()
        };
        assert_eq!(
            children[1],
            SplitNode::Split {
                direction: Direction::Column,
                size: 50.0,
                children: vec![SplitNode::leaf(t[1], 50.0), SplitNode::leaf(t[2], 50.0)],
            }
        );
        // Same direction as the parent: a sibling taking half.
        let mut g = SplitGroup::new(&t[..2], GridType::Vertical).unwrap();
        g.insert(t[2], Some(t[0]), Side::Left).unwrap();
        assert_eq!(g.tabs(), vec![t[2], t[0], t[1]]);
        assert_sizes(&g.layout, &[100.0 / 3.0; 3]);
    }

    #[test]
    fn growing_to_four_panes_keeps_them_equal() {
        let t = ids(4);
        let mut g = SplitGroup::new(&t[..2], GridType::Vertical).unwrap();
        g.insert(t[2], Some(t[1]), Side::Right).unwrap();
        g.insert(t[3], Some(t[2]), Side::Right).unwrap();
        assert_sizes(&g.layout, &[25.0; 4]);
    }

    #[test]
    fn insert_on_panel_side_wraps_root() {
        let t = ids(3);
        let mut g = SplitGroup::new(&t[..2], GridType::Vertical).unwrap();
        g.insert(t[2], None, Side::Top).unwrap();
        let SplitNode::Split {
            direction: Direction::Column,
            children,
            ..
        } = &g.layout
        else {
            panic!("{:?}", g.layout)
        };
        assert_eq!(children[0], SplitNode::leaf(t[2], 50.0));
        assert_sizes(&children[1], &[50.0, 50.0]);
    }

    #[test]
    fn insert_fifth_is_full() {
        let t = ids(5);
        let mut g = SplitGroup::new(&t[..4], GridType::Grid).unwrap();
        let before = g.clone();
        assert_eq!(g.insert(t[4], None, Side::Left), Err(SplitError::Full));
        assert_eq!(g, before);
    }

    #[test]
    fn insert_existing_is_already_in() {
        let t = ids(3);
        let mut g = SplitGroup::new(&t[..2], GridType::Grid).unwrap();
        assert_eq!(
            g.insert(t[0], Some(t[1]), Side::Left),
            Err(SplitError::AlreadyIn)
        );
        assert_eq!(
            g.insert(t[2], Some(Uuid::nil()), Side::Left),
            Err(SplitError::Missing)
        );
    }

    #[test]
    fn move_tab_rearranges() {
        let t = ids(3);
        let mut g = SplitGroup::new(&t, GridType::Vertical).unwrap();
        g.move_tab(t[0], t[2], Side::Right).unwrap();
        assert_eq!(g.tabs(), vec![t[1], t[2], t[0]]);
        assert!(valid(&g.layout));
        // Two panes: moving one under the other turns the row into a column.
        let mut g = SplitGroup::new(&t[..2], GridType::Vertical).unwrap();
        g.move_tab(t[0], t[1], Side::Bottom).unwrap();
        assert!(matches!(
            g.layout,
            SplitNode::Split {
                direction: Direction::Column,
                ..
            }
        ));
        assert_eq!(g.tabs(), vec![t[1], t[0]]);
    }

    fn row(sizes: &[f64]) -> SplitGroup {
        SplitGroup {
            id: Uuid::nil(),
            grid: GridType::Vertical,
            layout: SplitNode::Split {
                direction: Direction::Row,
                size: 100.0,
                children: sizes
                    .iter()
                    .enumerate()
                    .map(|(i, &s)| SplitNode::leaf(Uuid::from_u128(i as u128 + 1), s))
                    .collect(),
            },
        }
    }

    #[test]
    fn resize_shrinks_neighbours_to_min_then_stops() {
        let mut g = row(&[50.0, 30.0, 20.0]);
        g.resize(&[], 0, 60.0);
        assert_sizes(&g.layout, &[86.0, 7.0, 7.0]);
    }

    #[test]
    fn resize_back_and_forth_is_lossless() {
        let mut g = row(&[50.0, 30.0, 20.0]);
        g.resize(&[], 0, 10.0);
        g.resize(&[], 0, -10.0);
        assert_sizes(&g.layout, &[50.0, 30.0, 20.0]);
    }

    fn any_sizes() -> impl Strategy<Value = Vec<f64>> {
        proptest::collection::vec(1.0f64..10.0, 2..=4).prop_map(|w| {
            let mut g = row(&w);
            g.tidy();
            sizes(&g.layout)
        })
    }

    proptest! {
        #[test]
        fn resize_keeps_sum_100_and_min_7(
            start in any_sizes(),
            moves in proptest::collection::vec((0usize..3, -200.0f64..200.0), 1..10),
        ) {
            let mut g = row(&start);
            for (h, d) in moves {
                g.resize(&[], h % (start.len() - 1), d);
                let s = sizes(&g.layout);
                prop_assert!(close(s.iter().sum(), 100.0), "{s:?}");
                prop_assert!(s.iter().all(|&x| x >= MIN_PERCENT - 1e-9), "{s:?}");
            }
        }

        #[test]
        fn frames_tile_bounds_without_overlap(
            n in 2usize..=4,
            grid in prop_oneof![Just(GridType::Grid), Just(GridType::Vertical), Just(GridType::Horizontal)],
            w in 200.0f64..3000.0,
            h in 200.0f64..2000.0,
        ) {
            let g = SplitGroup::new(&ids(n), grid).unwrap();
            prop_assert!(valid(&g.layout));
            let bounds = Rect::new(10.0, 20.0, w, h);
            let l = g.frames(bounds, 8.0);
            prop_assert_eq!(l.panes.len(), n);
            let area: f64 = l.panes.iter().map(|(_, r)| r.w * r.h).sum::<f64>()
                + l.handles.iter().map(|h| h.rect.w * h.rect.h).sum::<f64>();
            prop_assert!((area - w * h).abs() < 1e-6 * w * h);
            let all: Vec<Rect> = l.panes.iter().map(|p| p.1).chain(l.handles.iter().map(|h| h.rect)).collect();
            for (i, a) in all.iter().enumerate() {
                prop_assert!(a.x >= bounds.x - 1e-9 && a.y >= bounds.y - 1e-9);
                prop_assert!(a.x + a.w <= bounds.x + w + 1e-6 && a.y + a.h <= bounds.y + h + 1e-6);
                for b in &all[i + 1..] {
                    let ox = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
                    let oy = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
                    prop_assert!(ox <= 1e-6 || oy <= 1e-6, "{a:?} overlaps {b:?}");
                }
            }
        }
    }

    #[test]
    fn handles_sit_in_gaps() {
        let g = SplitGroup::new(&ids(3), GridType::Grid).unwrap();
        let l = g.frames(Rect::new(0.0, 0.0, 808.0, 608.0), 8.0);
        assert_eq!(l.handles.len(), 2);
        let root = l.handles.iter().find(|h| h.path.is_empty()).unwrap();
        assert!(root.vertical);
        assert_eq!(root.rect, Rect::new(400.0, 0.0, 8.0, 608.0));
        assert!(close(root.percent, 50.0));
        assert!(close(root.span, 800.0));
        let col = l.handles.iter().find(|h| h.path == [0]).unwrap();
        assert!(!col.vertical);
        assert_eq!(col.rect, Rect::new(0.0, 300.0, 400.0, 8.0));
    }

    #[test]
    fn drop_side_quarter_rule() {
        let b = Rect::new(0.0, 0.0, 100.0, 100.0);
        assert_eq!(drop_side(b, 10.0, 50.0), Some(Side::Left));
        assert_eq!(drop_side(b, 95.0, 50.0), Some(Side::Right));
        assert_eq!(drop_side(b, 50.0, 10.0), Some(Side::Top));
        assert_eq!(drop_side(b, 50.0, 90.0), Some(Side::Bottom));
        assert_eq!(drop_side(b, 50.0, 50.0), None);
        assert_eq!(drop_side(b, 5.0, 15.0), Some(Side::Left));
        assert_eq!(drop_side(b, 15.0, 5.0), Some(Side::Top));
        assert_eq!(drop_side(b, 150.0, 50.0), None);
    }

    #[test]
    fn repair_fixes_bad_state() {
        let t = ids(5);
        let all = |_: Uuid| true;
        // Dead leaf.
        let mut g = SplitGroup::new(&t[..3], GridType::Vertical).unwrap();
        assert!(g.repair(&|id| id != t[1]));
        assert_eq!(g.tabs(), vec![t[0], t[2]]);
        assert!(valid(&g.layout));
        // Sizes that don't sum to 100.
        let mut g = row(&[80.0, 80.0]);
        assert!(g.repair(&all));
        assert_sizes(&g.layout, &[50.0, 50.0]);
        // A group of 5.
        let mut g = row(&[20.0; 5]);
        assert!(g.repair(&all));
        assert_eq!(g.tabs().len(), 4);
        assert!(valid(&g.layout));
        // A single-child node.
        let mut g = SplitGroup {
            id: Uuid::nil(),
            grid: GridType::Grid,
            layout: SplitNode::Split {
                direction: Direction::Row,
                size: 100.0,
                children: vec![
                    SplitNode::Split {
                        direction: Direction::Column,
                        size: 50.0,
                        children: vec![SplitNode::leaf(t[0], 100.0)],
                    },
                    SplitNode::leaf(t[1], 50.0),
                ],
            },
        };
        assert!(g.repair(&all));
        assert_eq!(g.layout, row(&[50.0, 50.0]).layout);
        // NaN and negative sizes.
        let mut g = row(&[f64::NAN, -3.0, 40.0]);
        assert!(g.repair(&all));
        assert!(valid(&g.layout), "{:?}", g.layout);
        let mut g = row(&[f64::NAN, f64::INFINITY]);
        assert!(g.repair(&all));
        assert_sizes(&g.layout, &[50.0, 50.0]);
        // One live tab: no group.
        let mut g = SplitGroup::new(&t[..2], GridType::Grid).unwrap();
        assert!(!g.repair(&|id| id == t[0]));
        // A duplicated tab counts once.
        let mut g = row(&[50.0, 50.0]);
        if let SplitNode::Split { children, .. } = &mut g.layout {
            children[1] = SplitNode::leaf(Uuid::from_u128(1), 50.0);
        }
        assert!(!g.repair(&all));
    }

    #[test]
    fn group_json_is_zen_shaped() {
        let g = SplitGroup::new(&ids(3), GridType::Grid).unwrap();
        let json = serde_json::to_string(&g).unwrap();
        for k in [
            "\"type\":\"splitter\"",
            "\"type\":\"leaf\"",
            "\"sizeInParent\"",
            "\"tabId\":\"00000000-0000-0000-0000-000000000001\"",
            "\"gridType\":\"grid\"",
            "\"direction\":\"column\"",
        ] {
            assert!(json.contains(k), "{k} in {json}");
        }
        assert_eq!(serde_json::from_str::<SplitGroup>(&json).unwrap(), g);
    }
}
