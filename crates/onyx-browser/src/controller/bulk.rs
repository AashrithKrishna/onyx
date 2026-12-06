//! Tab-menu and folder tools that act on several items: close above, Markdown links, sort or
//! gather a folder's tabs, make a folder from tabs, move a space's tabs to another space.

use onyx_core::changes::Change;
use onyx_core::model::{Parent, TreeError};
use onyx_core::tree::TabTree;
use uuid::Uuid;

use super::Controller;

/// `[title](url)`; brackets in the title are escaped, an empty title falls back to the URL.
pub fn markdown_link(title: &str, url: &str) -> String {
    let title = if title.trim().is_empty() {
        url
    } else {
        title.trim()
    };
    let title = title
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]");
    format!("[{title}]({url})")
}

fn folder_tabs(tree: &TabTree, folder: Uuid, out: &mut Vec<Uuid>) {
    for item in tree.children(&Parent::Folder { item_id: folder }) {
        if item.is_folder() {
            folder_tabs(tree, item.id, out);
        } else {
            out.push(item.id);
        }
    }
}

impl Controller {
    /// "Close tabs above": the tabs before `id` in the sidebar (Tabs section), empty for a pinned
    /// tab or favourite.
    pub fn tabs_above(&self, id: Uuid) -> Vec<Uuid> {
        let all = self.section_tabs(id);
        match all.iter().position(|t| *t == id) {
            Some(i) => all[..i].to_vec(),
            None => Vec::new(),
        }
    }

    /// Every tab inside a folder, subfolders included, in sidebar order.
    pub fn tabs_in_folder(&self, folder: Uuid) -> Vec<Uuid> {
        let mut out = Vec::new();
        folder_tabs(&self.tree, folder, &mut out);
        out
    }

    /// Alphabetizes a folder's direct children: subfolders first, then tabs, by title.
    /// One undo step.
    pub fn sort_folder(&mut self, folder: Uuid) -> Result<(), TreeError> {
        let parent = Parent::Folder { item_id: folder };
        let key = |i: &onyx_core::model::Item| {
            let title = match i.display_title() {
                "" => i.url().map(|u| u.to_string()).unwrap_or_default(),
                t => t.to_string(),
            };
            (!i.is_folder(), title.to_lowercase())
        };
        let mut kids: Vec<_> = self
            .tree
            .children(&parent)
            .into_iter()
            .map(|i| (key(i), i.id))
            .collect();
        kids.sort();
        self.edit(|tree, now| {
            let mut change = Change::default();
            let mut prev = None;
            for (_, id) in kids {
                change.merge(tree.move_item(id, parent.clone(), prev, None, now)?);
                prev = Some(id);
            }
            Ok(change)
        })
    }

    /// Moves `ids` (tabs or folders) into `folder`, in the order given. One undo step.
    pub fn move_into_folder(&mut self, ids: &[Uuid], folder: Uuid) -> Result<(), TreeError> {
        let parent = Parent::Folder { item_id: folder };
        let mut prev = self.tree.children(&parent).last().map(|i| i.id);
        let mut moves = Vec::new();
        for &id in ids.iter().filter(|&&i| i != folder) {
            moves.push((id, prev));
            prev = Some(id);
        }
        self.edit(|tree, now| {
            let mut change = Change::default();
            for (id, after) in moves {
                let cur = None;
                change.merge(tree.move_item(id, parent.clone(), after, cur, now)?);
            }
            Ok(change)
        })
    }

    /// "New folder with these tabs": a folder where the first item sits (in the current space's
    /// Tabs section when that was a favourite), holding all of `ids`.
    pub fn folder_with(&mut self, ids: &[Uuid], title: &str) -> Result<Uuid, TreeError> {
        let first = ids
            .first()
            .and_then(|i| self.tree.item(*i))
            .ok_or(TreeError::MissingItem)?;
        let parent = match &first.parent {
            Parent::Favorites { .. } => Parent::Tabs {
                space_id: self.current_space(),
            },
            p => p.clone(),
        };
        let folder = self.create_folder(title, parent)?;
        self.move_into_folder(ids, folder)?;
        Ok(folder)
    }

    /// Gives a tab, pinned tab, favourite or folder its own icon (a space icon's wire value),
    /// or with `None` takes it back. Undoable.
    pub fn set_item_icon(&mut self, item: Uuid, icon: Option<&str>) -> Result<(), TreeError> {
        self.edit(|tree, now| tree.set_icon(item, icon, now))
    }

    /// The space used before this one, if it still exists and is not this one ("most recent
    /// space" in a routing rule).
    pub fn recent_space(&self) -> Option<Uuid> {
        self.last_space
            .filter(|&s| s != self.current_space() && self.tree.space(s).is_some())
    }

    /// "Open link in space": a new tab at the top of `space`'s Tabs, left unselected (the
    /// space is not switched to). Returns the new tab.
    pub fn open_in_space(&mut self, url: url::Url, space: Uuid) -> Result<Uuid, TreeError> {
        self.tree.space(space).ok_or(TreeError::MissingSpace)?;
        let id = Uuid::new_v4();
        let parent = Parent::Tabs { space_id: space };
        self.edit(|tree, now| tree.create_tab(id, url, "", parent, None, now))?;
        self.device
            .opened_at
            .get_or_insert_default()
            .insert(id, onyx_core::swift_codable::now());
        Ok(id)
    }

    /// Moves every tab and folder of `from`'s Tabs section into `to` (pinned tabs and
    /// favourites stay). Returns how many items moved.
    pub fn move_all_tabs_to_space(&mut self, from: Uuid, to: Uuid) -> Result<usize, TreeError> {
        if from == to {
            return Ok(0);
        }
        let ids: Vec<Uuid> = self
            .tree
            .children(&Parent::Tabs { space_id: from })
            .iter()
            .map(|i| i.id)
            .collect();
        for &id in &ids {
            self.move_to_space(id, to)?;
        }
        Ok(ids.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_core::model::SidebarSection;
    use onyx_core::swift_codable::now;
    use url::Url;

    fn tab(c: &mut Controller, title: &str) -> Uuid {
        let url = Url::parse(&format!("https://example.com/{title}")).unwrap();
        c.new_tab(url, title, SidebarSection::Tabs).unwrap();
        c.selected().unwrap()
    }

    #[test]
    fn markdown_escapes_brackets_and_falls_back_to_url() {
        assert_eq!(
            markdown_link("A [b]", "https://x.io/"),
            "[A \\[b\\]](https://x.io/)"
        );
        assert_eq!(
            markdown_link("  ", "https://x.io/"),
            "[https://x.io/](https://x.io/)"
        );
    }

    #[test]
    fn last_tab_closing_is_reported_for_either_setting() {
        use std::{cell::Cell, rc::Rc};
        for (new_tab, close_window, expect) in [
            (false, false, false),
            (true, false, true),
            (false, true, true),
        ] {
            let mut c = Controller::new_private(now());
            let mut p = c.prefs().clone();
            (p.new_tab_when_last_closed, p.close_window_when_empty) = (new_tab, close_window);
            c.set_prefs(p);
            let seen = Rc::new(Cell::new(false));
            let flag = seen.clone();
            c.subscribe(Box::new(move |e| {
                if matches!(e, crate::Event::LastTabClosed(_)) {
                    flag.set(true);
                }
            }));
            tab(&mut c, "only");
            let space = c.current_space();
            let ids: Vec<Uuid> = c
                .tree()
                .children(&Parent::Tabs { space_id: space })
                .iter()
                .map(|i| i.id)
                .collect();
            for id in ids {
                c.close(id).unwrap();
            }
            assert_eq!(seen.get(), expect, "{new_tab} {close_window}");
        }
    }

    #[test]
    fn open_in_space_adds_a_tab_there_and_keeps_the_selection() {
        let mut c = Controller::new_private(now());
        let here = tab(&mut c, "here");
        let other = c.new_space("B", "", "#112233", false).unwrap();
        c.switch_space(c.tree().ordered_spaces()[0].id).unwrap();
        let url = Url::parse("https://example.com/new").unwrap();
        let t = c.open_in_space(url, other).unwrap();
        assert_eq!(c.tree().space_id_of(t), Some(other));
        assert_eq!(c.selected(), Some(here));
        assert!(
            c.open_in_space(Url::parse("https://a.b/").unwrap(), Uuid::new_v4())
                .is_err()
        );
    }

    #[test]
    fn custom_icons_set_clear_undo_and_round_trip() {
        let mut c = Controller::new_private(now());
        let t = tab(&mut c, "i");
        let folder = c.folder_with(&[t], "F").unwrap();
        for id in [t, folder] {
            c.set_item_icon(id, Some("star")).unwrap();
            assert_eq!(
                c.tree().item(id).unwrap().custom_icon.as_deref(),
                Some("star")
            );
            c.set_item_icon(id, None).unwrap();
            assert_eq!(c.tree().item(id).unwrap().custom_icon, None);
        }
        c.set_item_icon(t, Some("")).unwrap();
        assert_eq!(c.tree().item(t).unwrap().custom_icon.as_deref(), Some(""));
        c.undo().unwrap();
        assert_eq!(c.tree().item(t).unwrap().custom_icon, None);
        // The wire value survives a save and load; an unset icon adds no key.
        let item = c.tree().item(t).unwrap().clone();
        assert!(!serde_json::to_string(&item).unwrap().contains("customIcon"));
        let mut with = item;
        with.custom_icon = Some("image:AB".into());
        let back: onyx_core::model::Item =
            serde_json::from_str(&serde_json::to_string(&with).unwrap()).unwrap();
        assert_eq!(back.custom_icon.as_deref(), Some("image:AB"));
    }

    #[test]
    fn above_and_sort_and_gather() {
        let mut c = Controller::new_private(now());
        let ids: Vec<Uuid> = ["c", "a", "b"].iter().map(|t| tab(&mut c, t)).collect();
        // New tabs open at the top: the list reads b, a, c, and the first tab is still there.
        let list = c.section_tabs(ids[2]);
        let at = list.iter().position(|t| *t == ids[1]).unwrap();
        assert_eq!(c.tabs_above(ids[1]), list[..at].to_vec());
        assert!(c.tabs_above(list[0]).is_empty());
        let space = c.current_space();
        let folder = c.folder_with(&ids, "F").unwrap();
        assert_eq!(c.tabs_in_folder(folder).len(), 3);
        c.sort_folder(folder).unwrap();
        let titles: Vec<String> = c
            .tree()
            .children(&Parent::Folder { item_id: folder })
            .iter()
            .map(|i| i.page_title().unwrap().to_string())
            .collect();
        assert_eq!(titles, ["a", "b", "c"]);
        // Move the folder's space-mates to a second space.
        let other = c.new_space("B", "", "#112233", false).unwrap();
        let moved = c.move_all_tabs_to_space(space, other).unwrap();
        assert!(moved >= 1);
        assert!(
            c.tree()
                .children(&Parent::Tabs { space_id: space })
                .is_empty()
        );
        assert_eq!(c.tabs_in_folder(folder).len(), 3);
    }
}
