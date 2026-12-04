//! Bulk imports from other browsers: one tree edit that is saved at once and not undoable
//! (the pre-import backup is the safety net).

use onyx_core::swift_codable::Date;
use onyx_core::tree::TabTree;

use super::{Controller, Event};

impl Controller {
    /// False for a private window and for files from a newer Onyx (read-only).
    pub fn can_import(&self) -> bool {
        self.store.as_ref().is_some_and(|s| !s.is_read_only())
    }

    /// Runs `f` on the tree, repairs whatever it broke, saves and emits `TreeChanged`. The undo
    /// stack is left as it was. `None`, with `f` never called, when [`Self::can_import`] is false.
    pub fn apply_import<R>(
        &mut self,
        now: Date,
        f: impl FnOnce(&mut TabTree, Date) -> R,
    ) -> Option<R> {
        if !self.can_import() {
            return None;
        }
        let out = f(&mut self.tree, now);
        self.tree.repair(now);
        self.device.prune(&self.tree);
        self.save();
        self.emit(&Event::TreeChanged);
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::path::Path;
    use std::rc::Rc;

    use onyx_core::model::Parent;
    use onyx_core::swift_codable::now;
    use onyx_core::tree::TabTree;
    use onyx_store::tabs::TabStore;
    use url::Url;
    use uuid::Uuid;

    use super::*;

    fn controller() -> (tempfile::TempDir, Controller) {
        let dir = tempfile::tempdir().unwrap();
        let c = Controller::new(TabStore::open(dir.path().to_path_buf()), now());
        (dir, c)
    }

    fn add_tab(tree: &mut TabTree, at: Date) -> Uuid {
        let space = tree.ordered_spaces()[0].id;
        let id = Uuid::new_v4();
        tree.create_tab(
            id,
            Url::parse("https://example.com/").unwrap(),
            "Example",
            Parent::Tabs { space_id: space },
            None,
            at,
        )
        .unwrap();
        id
    }

    #[test]
    fn apply_import_saves_and_emits_tree_changed() {
        let (dir, mut c) = controller();
        let seen = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&seen);
        c.subscribe(Box::new(move |e| sink.borrow_mut().push(e.clone())));
        let id = c.apply_import(now(), add_tab).unwrap();
        c.flush();
        assert!(seen.borrow().contains(&Event::TreeChanged));
        let saved = TabStore::open(dir.path().to_path_buf()).load(now());
        assert!(saved.tree.item(id).is_some());
    }

    #[test]
    fn apply_import_keeps_undo_stack() {
        let (_dir, mut c) = controller();
        c.new_space("School", "circle", "#7C7C7C", false).unwrap();
        let spaces = c.tree().ordered_spaces().len();
        let id = c.apply_import(now(), add_tab).unwrap();
        c.undo().unwrap();
        // The undo took back the space, not the import.
        assert_eq!(c.tree().ordered_spaces().len(), spaces - 1);
        assert!(c.tree().item(id).is_some_and(|i| i.deleted_at.is_none()));
    }

    #[test]
    fn apply_import_repairs_what_f_broke() {
        let (_dir, mut c) = controller();
        let orphan = c
            .apply_import(now(), |tree, at| {
                let id = add_tab(tree, at);
                let item = tree.items.iter_mut().find(|i| i.id == id).unwrap();
                item.parent = Parent::Folder {
                    item_id: Uuid::new_v4(),
                };
                id
            })
            .unwrap();
        let mut copy = c.tree().clone();
        assert!(!copy.repair(now()), "the tree still needed repair");
        assert!(c.tree().item(orphan).is_some());
    }

    fn write_newer(dir: &Path) {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../onyx-core/tests/fixtures");
        for (from, to) in [
            ("nook-v2-structure.json", "structure.json"),
            ("nook-v2-device.json", "device.json"),
        ] {
            let mut v: serde_json::Value =
                serde_json::from_slice(&std::fs::read(fixtures.join(from)).unwrap()).unwrap();
            v["schemaVersion"] = 999.into();
            std::fs::write(dir.join(to), serde_json::to_vec(&v).unwrap()).unwrap();
        }
    }

    #[test]
    fn read_only_store_refuses_import() {
        let dir = tempfile::tempdir().unwrap();
        write_newer(dir.path());
        let mut c = Controller::new(TabStore::open(dir.path().to_path_buf()), now());
        assert!(!c.can_import());
        let mut called = false;
        assert!(c.apply_import(now(), |_, _| called = true).is_none());
        assert!(!called);
    }

    #[test]
    fn private_controller_refuses_import() {
        let mut c = Controller::new_private(now());
        assert!(!c.can_import());
        assert!(c.apply_import(now(), add_tab).is_none());
    }
}
