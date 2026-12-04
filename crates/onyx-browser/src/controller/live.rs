//! Live folders: folders whose tabs follow a source (onyx-live). The controller only stores
//! them; fetching and reconciling are the app's (it passes the reconcile in as a closure).

use std::collections::HashSet;

use onyx_core::changes::Change;
use onyx_core::model::{Date, LiveSource, Parent, TreeError};
use onyx_core::swift_codable::now;
use onyx_core::tree::TabTree;
use url::Url;
use uuid::Uuid;

use super::Controller;

impl Controller {
    /// The space's live folder for `source` (its raw value), made at the top of the space's
    /// pinned section when it has none, and opened.
    pub fn create_live_folder(
        &mut self,
        source: &str,
        title: &str,
        space: Uuid,
    ) -> Result<Uuid, TreeError> {
        let existing = self
            .live_folders()
            .into_iter()
            .find(|(id, raw)| raw == source && self.tree.space_id_of(*id) == Some(space));
        let id = match existing {
            Some((id, _)) => id,
            None => {
                let id = Uuid::new_v4();
                let live = Some(LiveSource(source.to_string()));
                let parent = Parent::Pinned { space_id: space };
                self.edit(|tree, now| tree.create_folder(id, title, parent, None, live, now))?;
                id
            }
        };
        if !self.device.open_folders.contains(&id) {
            self.toggle_folder(id)?;
        }
        Ok(id)
    }

    /// Every live folder as (folder, raw source).
    pub fn live_folders(&self) -> Vec<(Uuid, String)> {
        self.tree
            .items
            .iter()
            .filter(|i| i.deleted_at.is_none() && i.is_folder())
            .filter_map(|i| Some((i.id, i.live.as_ref()?.0.clone())))
            .collect()
    }

    /// Pages the person removed from `folder`, which a refresh must not add back.
    pub fn live_dismissed(&self, folder: Uuid) -> HashSet<Url> {
        self.device
            .live_dismissed
            .as_ref()
            .and_then(|m| m.get(&folder))
            .cloned()
            .unwrap_or_default()
    }

    pub fn set_live_dismissed(&mut self, folder: Uuid, urls: HashSet<Url>) {
        let map = self.device.live_dismissed.get_or_insert_default();
        if urls.is_empty() {
            map.remove(&folder);
        } else {
            map.insert(folder, urls);
        }
    }

    /// A refresh's tree edit (onyx-live's `reconcile`). Not an undo step: undo stays with the
    /// person's own edits.
    pub fn apply_live(
        &mut self,
        f: impl FnOnce(&mut TabTree, Date) -> Result<Change, TreeError>,
    ) -> Result<(), TreeError> {
        let change = f(&mut self.tree, now())?;
        if !change.is_empty() {
            self.after_tree_change();
        }
        Ok(())
    }

    /// Tabs in a live folder that were never selected on this device.
    pub fn unread_in(&self, folder: Uuid) -> usize {
        let seen = self.device.last_active.as_ref();
        self.tree
            .children(&Parent::Folder { item_id: folder })
            .iter()
            .filter(|c| !c.is_folder() && !seen.is_some_and(|s| s.contains_key(&c.id)))
            .count()
    }

    /// Before `item` closes: a tab closed out of a live folder stays out until it leaves the
    /// source.
    pub(super) fn note_live_dismissal(&mut self, item: Uuid) {
        let Some(it) = self.tree.item(item) else {
            return;
        };
        let (Parent::Folder { item_id: folder }, Some(url)) = (&it.parent, it.url()) else {
            return;
        };
        let (folder, url) = (*folder, url.clone());
        if self.tree.item(folder).is_some_and(|f| f.live.is_some()) {
            let mut set = self.live_dismissed(folder);
            set.insert(url);
            self.set_live_dismissed(folder, set);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_core::model::SidebarSection;
    use onyx_store::tabs::TabStore;

    fn controller() -> (tempfile::TempDir, Controller) {
        let dir = tempfile::tempdir().unwrap();
        let c = Controller::new(TabStore::open(dir.path().to_path_buf()), now());
        (dir, c)
    }

    fn add(c: &mut Controller, folder: Uuid, n: usize) -> Uuid {
        let id = Uuid::new_v4();
        let url = Url::parse(&format!("https://github.com/o/r/pull/{n}")).unwrap();
        c.apply_live(|t, now| {
            t.create_tab(id, url, "PR", Parent::Folder { item_id: folder }, None, now)
        })
        .unwrap();
        id
    }

    #[test]
    fn one_folder_per_space_and_source_at_top_of_pinned_and_open() {
        let (_d, mut c) = controller();
        let space = c.current_space();
        let a = c
            .create_live_folder("githubPulls", "Pull requests", space)
            .unwrap();
        let b = c
            .create_live_folder("githubPulls", "Pull requests", space)
            .unwrap();
        assert_eq!(a, b);
        assert_eq!(c.live_folders(), [(a, "githubPulls".to_string())]);
        assert_eq!(
            c.tree().section_of(a),
            Some(Parent::Pinned { space_id: space })
        );
        assert!(c.device().open_folders.contains(&a));
        let other = c.new_space("Work", "circle", "#7C7C7C", false).unwrap();
        assert_ne!(
            c.create_live_folder("githubPulls", "Pull requests", other)
                .unwrap(),
            a
        );
    }

    #[test]
    fn apply_live_is_not_an_undo_step_and_unread_counts_unselected_tabs() {
        let (_d, mut c) = controller();
        c.new_tab(
            Url::parse("https://a.example/").unwrap(),
            "A",
            SidebarSection::Tabs,
        )
        .unwrap();
        let space = c.current_space();
        let folder = c
            .create_live_folder("githubPulls", "Pull requests", space)
            .unwrap();
        let first = add(&mut c, folder, 1);
        add(&mut c, folder, 2);
        assert_eq!(c.unread_in(folder), 2);
        c.select(first).unwrap();
        assert_eq!(c.unread_in(folder), 1);
        // Undo removes the folder (the person's edit), not just one live tab.
        c.undo().unwrap();
        assert!(c.tree().item(folder).is_none());
    }

    #[test]
    fn closing_a_live_tab_dismisses_its_page() {
        let (_d, mut c) = controller();
        let space = c.current_space();
        let folder = c
            .create_live_folder("githubPulls", "Pull requests", space)
            .unwrap();
        let tab = add(&mut c, folder, 7);
        assert!(c.live_dismissed(folder).is_empty());
        c.close(tab).unwrap();
        let gone = Url::parse("https://github.com/o/r/pull/7").unwrap();
        assert_eq!(c.live_dismissed(folder), HashSet::from([gone]));
        c.set_live_dismissed(folder, HashSet::new());
        assert!(c.live_dismissed(folder).is_empty());
    }
}
