//! Split view intents over the controller (Zen's `splitTabs` and friends) and the `split.*`
//! settings keys. The groups live in `DeviceState.splits`; `Splits` holds no state.

use onyx_core::device::DeviceState;
use onyx_core::split::{GridType, MAX_PANES, Side, SplitError, SplitGroup};
use onyx_settings::{Key, Registry};
use uuid::Uuid;

use crate::Controller;

pub struct Splits;

fn groups(d: &mut DeviceState) -> &mut Vec<SplitGroup> {
    d.splits.get_or_insert_with(Vec::new)
}

/// Takes `tab` out of its group; a group left with one tab ends.
fn leave(d: &mut DeviceState, tab: Uuid) {
    if let Some(gs) = &mut d.splits {
        gs.retain_mut(|g| !g.contains(tab) || g.remove(tab));
        if gs.is_empty() {
            d.splits = None;
        }
    }
}

impl Splits {
    /// Zen's `splitTabs`: tabs already in another group leave it first. The first tab is
    /// selected.
    pub fn split(c: &mut Controller, tabs: &[Uuid], grid: GridType) -> Result<Uuid, SplitError> {
        if tabs.len() > MAX_PANES {
            return Err(SplitError::Full);
        }
        if tabs
            .iter()
            .any(|&t| c.tree().item(t).is_none_or(|i| i.is_folder()))
        {
            return Err(SplitError::Missing);
        }
        let group = SplitGroup::new(tabs, grid).ok_or(SplitError::Missing)?;
        let id = group.id;
        c.edit_device(true, |d| {
            tabs.iter().for_each(|&t| leave(d, t));
            groups(d).push(group);
        });
        let _ = c.select(tabs[0]);
        Ok(id)
    }

    /// Adds `tab` to the selected tab's group on `side` of it, or makes a group of the two
    /// (Option-click, Peek's split button, a tab dropped on the page).
    pub fn split_with_current(
        c: &mut Controller,
        tab: Uuid,
        side: Side,
    ) -> Result<Uuid, SplitError> {
        let current = c.selected().ok_or(SplitError::Missing)?;
        if current == tab {
            return Err(SplitError::AlreadyIn);
        }
        if c.tree().item(tab).is_none_or(|i| i.is_folder()) {
            return Err(SplitError::Missing);
        }
        if let Some(g) = c.device().group_of(current) {
            if g.contains(tab) {
                return Err(SplitError::AlreadyIn);
            }
            if g.tabs().len() >= MAX_PANES {
                return Err(SplitError::Full);
            }
            let gid = g.id;
            return c.edit_device(true, |d| {
                leave(d, tab);
                let g = groups(d).iter_mut().find(|g| g.id == gid).expect("group");
                g.insert(tab, Some(current), side).map(|()| gid)
            });
        }
        let (pair, grid) = match side {
            Side::Left => ([tab, current], GridType::Vertical),
            Side::Right => ([current, tab], GridType::Vertical),
            Side::Top => ([tab, current], GridType::Horizontal),
            Side::Bottom => ([current, tab], GridType::Horizontal),
        };
        let group = SplitGroup::new(&pair, grid).expect("two tabs");
        let id = group.id;
        c.edit_device(true, |d| {
            leave(d, tab);
            groups(d).push(group);
        });
        Ok(id)
    }

    pub fn remove(c: &mut Controller, tab: Uuid) {
        if c.device().group_of(tab).is_some() {
            c.edit_device(true, |d| leave(d, tab));
        }
    }

    pub fn unsplit(c: &mut Controller, group: Uuid) {
        c.edit_device(true, |d| {
            if let Some(gs) = &mut d.splits {
                gs.retain(|g| g.id != group);
                if gs.is_empty() {
                    d.splits = None;
                }
            }
        });
    }

    fn with_group<R>(
        c: &mut Controller,
        group: Uuid,
        notify: bool,
        f: impl FnOnce(&mut SplitGroup) -> R,
    ) -> Option<R> {
        c.device().splits.as_ref()?.iter().find(|g| g.id == group)?;
        Some(c.edit_device(notify, |d| {
            f(groups(d).iter_mut().find(|g| g.id == group).expect("group"))
        }))
    }

    pub fn set_grid(c: &mut Controller, group: Uuid, grid: GridType) {
        Self::with_group(c, group, true, |g| g.set_grid(grid));
    }

    /// Saves without `TreeChanged`: a handle drag calls this per mouse event.
    pub fn resize(c: &mut Controller, group: Uuid, path: &[usize], handle: usize, delta: f64) {
        Self::with_group(c, group, false, |g| g.resize(path, handle, delta));
    }

    pub fn move_tab(
        c: &mut Controller,
        group: Uuid,
        tab: Uuid,
        target: Uuid,
        side: Side,
    ) -> Result<(), SplitError> {
        Self::with_group(c, group, true, |g| g.move_tab(tab, target, side))
            .unwrap_or(Err(SplitError::Missing))
    }

    /// A closed tab leaves its group. The controller's prune already drops dead panes; this
    /// covers a close the tree keeps (a pinned tab's page ending).
    pub fn on_tab_closed(c: &mut Controller, tab: Uuid) {
        Self::remove(c, tab);
    }

    /// A tab moved to another space leaves its group.
    pub fn on_tab_moved_to_space(c: &mut Controller, tab: Uuid, space: Uuid) {
        let others_there = c.device().group_of(tab).is_some_and(|g| {
            g.tabs()
                .iter()
                .all(|&t| c.tree().space_id_of(t) == Some(space))
        });
        if !others_there {
            Self::remove(c, tab);
        }
    }

    /// The tabs on screen: the selected tab's group, or just the selected tab.
    pub fn visible(c: &Controller) -> Vec<Uuid> {
        let Some(sel) = c.selected() else {
            return Vec::new();
        };
        c.device()
            .group_of(sel)
            .map_or_else(|| vec![sel], SplitGroup::tabs)
    }
}

pub struct SplitKeys {
    pub tab_drop: Key<bool>,
    pub tab_click: Key<bool>,
    pub drag_over: Key<bool>,
    pub drag_over_delay_ms: Key<u64>,
    pub drag_over_threshold_px: Key<f64>,
    pub rearrange_hover_px: Key<f64>,
    pub min_percent: Key<f64>,
}

const KW: &[&str] = &["split", "panes", "side by side"];

/// Zen 1.25b's `split-view.yaml` defaults.
pub fn register(r: &mut Registry) -> SplitKeys {
    SplitKeys {
        tab_drop: r.register(
            "split.tab_drop",
            true,
            "Drop a tab on the page to split",
            KW,
        ),
        tab_click: r.register(
            "split.tab_click",
            true,
            "Option-click a tab to split it with the current tab",
            KW,
        ),
        drag_over: r.register(
            "split.drag_over",
            true,
            "Split when a tab is dragged over the page",
            KW,
        ),
        drag_over_delay_ms: r.register(
            "split.drag_over_delay_ms",
            500,
            "Split view drag delay (ms)",
            KW,
        ),
        drag_over_threshold_px: r.register(
            "split.drag_over_threshold_px",
            40.0,
            "Split view drag distance into the page (px)",
            KW,
        ),
        rearrange_hover_px: r.register(
            "split.rearrange_hover_px",
            24.0,
            "Split view pane header hover size (px)",
            KW,
        ),
        min_percent: r.register(
            "split.min_percent",
            onyx_core::split::MIN_PERCENT,
            "Smallest split view pane (percent)",
            KW,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_core::model::SidebarSection;
    use onyx_core::swift_codable::now;
    use onyx_store::tabs::TabStore;
    use url::Url;

    fn controller() -> (tempfile::TempDir, Controller) {
        let dir = tempfile::tempdir().unwrap();
        let c = Controller::new(TabStore::open(dir.path().to_path_buf()), now());
        (dir, c)
    }

    fn tabs(c: &mut Controller, n: usize) -> Vec<Uuid> {
        (0..n)
            .map(|i| {
                let url = Url::parse(&format!("https://example.com/{i}")).unwrap();
                c.new_tab(url, "t", SidebarSection::Tabs).unwrap();
                c.selected().unwrap()
            })
            .collect()
    }

    #[test]
    fn split_two_tabs_then_select_shows_group() {
        let (_d, mut c) = controller();
        let t = tabs(&mut c, 3);
        Splits::split(&mut c, &t[..2], GridType::Vertical).unwrap();
        assert_eq!(c.selected(), Some(t[0]));
        c.select(t[1]).unwrap();
        assert_eq!(Splits::visible(&c), t[..2].to_vec());
        c.select(t[2]).unwrap();
        assert_eq!(Splits::visible(&c), vec![t[2]]);
    }

    #[test]
    fn split_with_current_grows_group_to_four_then_refuses() {
        let (_d, mut c) = controller();
        let t = tabs(&mut c, 5);
        c.select(t[0]).unwrap();
        let g = Splits::split_with_current(&mut c, t[1], Side::Right).unwrap();
        for &x in &t[2..4] {
            assert_eq!(Splits::split_with_current(&mut c, x, Side::Right), Ok(g));
        }
        let before = c.device().splits.clone();
        assert_eq!(
            Splits::split_with_current(&mut c, t[4], Side::Right),
            Err(SplitError::Full)
        );
        assert_eq!(c.device().splits, before);
        assert_eq!(Splits::visible(&c).len(), 4);
    }

    #[test]
    fn closing_pane_tab_collapses_group() {
        let (_d, mut c) = controller();
        let t = tabs(&mut c, 3);
        Splits::split(&mut c, &t, GridType::Grid).unwrap();
        c.close(t[0]).unwrap();
        Splits::on_tab_closed(&mut c, t[0]);
        assert_eq!(c.device().group_of(t[1]).unwrap().tabs(), vec![t[1], t[2]]);
    }

    #[test]
    fn closing_second_last_tab_ends_split() {
        let (_d, mut c) = controller();
        let t = tabs(&mut c, 2);
        Splits::split(&mut c, &t, GridType::Vertical).unwrap();
        c.close(t[1]).unwrap();
        Splits::on_tab_closed(&mut c, t[1]);
        assert_eq!(c.device().splits, None);
    }

    #[test]
    fn moving_pane_tab_to_other_space_leaves_group() {
        let (_d, mut c) = controller();
        let t = tabs(&mut c, 3);
        Splits::split(&mut c, &t, GridType::Vertical).unwrap();
        let other = c.new_space("Work", "circle", "#7C7C7C", false).unwrap();
        c.move_to_space(t[0], other).unwrap();
        Splits::on_tab_moved_to_space(&mut c, t[0], other);
        assert!(c.device().group_of(t[0]).is_none());
        assert_eq!(c.device().group_of(t[1]).unwrap().tabs(), vec![t[1], t[2]]);
    }

    #[test]
    fn tab_in_one_group_moves_when_split_into_another() {
        let (_d, mut c) = controller();
        let t = tabs(&mut c, 4);
        Splits::split(&mut c, &t[..3], GridType::Vertical).unwrap();
        let g2 = Splits::split(&mut c, &[t[2], t[3]], GridType::Vertical).unwrap();
        assert_eq!(c.device().group_of(t[2]).unwrap().id, g2);
        assert_eq!(c.device().group_of(t[0]).unwrap().tabs(), vec![t[0], t[1]]);
        // A pair loses one and ends.
        Splits::split(&mut c, &[t[0], t[3]], GridType::Vertical).unwrap();
        assert!(c.device().group_of(t[1]).is_none());
        assert!(c.device().group_of(t[2]).is_none());
    }

    #[test]
    fn split_survives_reload() {
        let (dir, mut c) = controller();
        let t = tabs(&mut c, 3);
        let g = Splits::split(&mut c, &t, GridType::Grid).unwrap();
        Splits::resize(&mut c, g, &[], 0, 10.0);
        let before = c.device().splits.clone();
        c.flush();
        drop(c);
        let c = Controller::new(TabStore::open(dir.path().to_path_buf()), now());
        assert_eq!(c.device().splits, before);
    }

    #[test]
    fn private_controller_never_writes_splits() {
        let mut c = Controller::new_private(now());
        let t = tabs(&mut c, 2);
        Splits::split(&mut c, &t, GridType::Vertical).unwrap();
        c.flush();
        // The group lives in memory only: a private controller has no store to write to.
        assert!(c.is_private() && c.save_error().is_none());
        assert!(c.device().group_of(t[0]).is_some());
    }

    #[test]
    fn keys_register_with_zen_defaults() {
        let mut r = Registry::default();
        let k = register(&mut r);
        assert!(r.get(&k.tab_drop) && r.get(&k.tab_click) && r.get(&k.drag_over));
        assert_eq!(r.get(&k.drag_over_delay_ms), 500);
        assert_eq!(r.get(&k.drag_over_threshold_px), 40.0);
        assert_eq!(r.get(&k.rearrange_hover_px), 24.0);
        assert_eq!(r.get(&k.min_percent), 7.0);
    }

    #[test]
    fn keys_are_searchable() {
        let mut r = Registry::default();
        register(&mut r);
        let hits = r.search("split");
        for k in [
            "split.tab_drop",
            "split.tab_click",
            "split.drag_over",
            "split.drag_over_delay_ms",
            "split.drag_over_threshold_px",
            "split.rearrange_hover_px",
            "split.min_percent",
        ] {
            assert!(hits.contains(&k), "{k}");
        }
    }
}
