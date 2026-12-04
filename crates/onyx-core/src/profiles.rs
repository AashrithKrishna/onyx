//! Profiles, ported from NookTabsCore's `Profiles.swift`. A profile is the spaces that share one
//! website data store (logins, cookies). It has no record of its own: its id is the store id and
//! its name and icon ride on its spaces.

use std::collections::HashMap;

use uuid::Uuid;

use crate::changes::Change;
use crate::icon::{Glyph, Icon, PROFILE_SYMBOL, colour_of};
use crate::model::{Date, SpaceRecord, TreeError};
use crate::tree::{TabTree, is_agent_icon};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileSummary {
    /// The data store id.
    pub id: Uuid,
    pub name: String,
    pub icon: Icon,
    pub space_ids: Vec<Uuid>,
}

impl TabTree {
    /// Every profile in space order. The agent space borrows a store and belongs to none.
    pub fn profiles(&self) -> Vec<ProfileSummary> {
        let mut order: Vec<Uuid> = Vec::new();
        let mut members: HashMap<Uuid, Vec<&SpaceRecord>> = HashMap::new();
        for space in self.ordered_spaces() {
            if is_agent_icon(&space.icon) {
                continue;
            }
            let store = space.data_store_id.unwrap_or(space.id);
            let group = members.entry(store).or_default();
            if group.is_empty() {
                order.push(store);
            }
            group.push(space);
        }
        order
            .into_iter()
            .map(|store| {
                let spaces = &members[&store];
                let first = spaces[0];
                // Each space carries the name; the first set one wins if two disagree after a sync.
                let name = spaces
                    .iter()
                    .find_map(|s| s.profile_name.clone())
                    .unwrap_or_else(|| first.name.clone());
                let glyph = spaces
                    .iter()
                    .find_map(|s| s.profile_icon.as_deref())
                    .map_or_else(|| Glyph::Symbol(PROFILE_SYMBOL.to_owned()), Glyph::parse);
                ProfileSummary {
                    id: store,
                    name,
                    icon: Icon {
                        glyph,
                        colour: colour_of(first),
                    },
                    space_ids: spaces.iter().map(|s| s.id).collect(),
                }
            })
            .collect()
    }

    pub fn profile_of_space(&self, space: Uuid) -> Option<ProfileSummary> {
        self.profiles()
            .into_iter()
            .find(|p| p.space_ids.contains(&space))
    }

    /// The data store a space's pages use. Works on tombstoned spaces too, so a deleted space
    /// still holds on to its store until it is gone for good.
    pub fn store_of(&self, space: Uuid) -> Option<Uuid> {
        self.raw_space(space)
            .map(|s| s.data_store_id.unwrap_or(s.id))
    }

    /// Moves a space into the profile whose store is `store`, or into a new profile (named
    /// `name`) when `None`.
    pub fn set_profile(
        &mut self,
        space: Uuid,
        store: Option<Uuid>,
        name: Option<&str>,
        now: Date,
    ) -> Result<Change, TreeError> {
        let mut target = self
            .space(space)
            .filter(|s| !is_agent_icon(&s.icon))
            .cloned()
            .ok_or(TreeError::MissingSpace)?;
        // Never back to `None`: the space's own id may still be the store of spaces it left.
        target.data_store_id = Some(store.unwrap_or_else(Uuid::new_v4));
        target.profile_name = if store.is_none() {
            name.map(str::to_owned)
        } else {
            None
        };
        target.profile_icon = None;
        target.modified_at = now;
        let mut change = Change::default();
        self.record_space(&mut change, target);
        Ok(change)
    }

    /// Renames and/or re-icons every space of a profile (Nook's `renameProfile`, plus the icon).
    pub fn update_profile(
        &mut self,
        store: Uuid,
        name: Option<&str>,
        icon: Option<&str>,
        now: Date,
    ) -> Result<Change, TreeError> {
        let profile = self
            .profiles()
            .into_iter()
            .find(|p| p.id == store)
            .ok_or(TreeError::MissingSpace)?;
        let mut change = Change::default();
        for id in profile.space_ids {
            let Some(mut space) = self.space(id).cloned() else {
                continue;
            };
            let before = space.clone();
            if let Some(name) = name {
                space.profile_name = Some(name.to_owned());
            }
            if let Some(icon) = icon {
                space.profile_icon = Some(icon.to_owned());
            }
            if space == before {
                continue;
            }
            space.modified_at = now;
            self.record_space(&mut change, space);
        }
        Ok(change)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::*;

    fn agent(f: &mut Fixture) -> Uuid {
        let id = Uuid::new_v4();
        f.tree
            .create_space(
                id,
                "Agent",
                "nook.agent:sparkles",
                "#000000",
                None,
                FIXED_NOW,
            )
            .unwrap();
        f.tree
            .spaces
            .iter_mut()
            .find(|s| s.id == id)
            .unwrap()
            .data_store_id = Some(f.space_a);
        id
    }

    #[test]
    fn spaces_without_store_are_their_own_profile() {
        let f = Fixture::new();
        let profiles = f.tree.profiles();
        assert_eq!(
            profiles.iter().map(|p| p.id).collect::<Vec<_>>(),
            [f.space_a, f.space_b]
        );
        assert_eq!(
            profiles.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["A", "B"]
        );
        assert_eq!(f.tree.store_of(f.space_a), Some(f.space_a));
    }

    #[test]
    fn shared_store_groups_spaces_in_space_order() {
        let mut f = Fixture::new();
        let c = Uuid::new_v4();
        f.tree
            .create_space(c, "C", "", "#000", Some(f.space_b), FIXED_NOW)
            .unwrap();
        f.tree
            .set_profile(c, Some(f.space_a), None, FIXED_NOW)
            .unwrap();
        f.tree
            .update_profile(f.space_a, Some("Work"), None, FIXED_NOW)
            .unwrap();
        let profiles = f.tree.profiles();
        assert_eq!(profiles.len(), 2);
        assert_eq!(profiles[0].space_ids, [f.space_a, c]);
        assert_eq!(profiles[0].name, "Work");
        assert_eq!(profiles[1].space_ids, [f.space_b]);
        assert_eq!(f.tree.store_of(c), Some(f.space_a));
        assert_eq!(f.tree.profile_of_space(c).unwrap().name, "Work");
    }

    #[test]
    fn set_profile_none_never_returns_to_nil() {
        let mut f = Fixture::new();
        f.tree
            .set_profile(f.space_b, Some(f.space_a), None, FIXED_NOW)
            .unwrap();
        assert_eq!(f.tree.profiles().len(), 1);
        // Spaces that share keep sharing when one leaves for a new profile.
        f.tree
            .set_profile(f.space_a, None, Some("Side"), FIXED_NOW)
            .unwrap();
        let store = f.tree.space(f.space_a).unwrap().data_store_id;
        assert!(store.is_some() && store != Some(f.space_a));
        assert_eq!(f.tree.store_of(f.space_b), Some(f.space_a));
        assert_eq!(f.tree.profile_of_space(f.space_a).unwrap().name, "Side");
        assert_eq!(f.tree.profiles().len(), 2);
    }

    #[test]
    fn update_profile_renames_and_reicons_every_member() {
        let mut f = Fixture::new();
        f.tree
            .set_profile(f.space_b, Some(f.space_a), None, FIXED_NOW)
            .unwrap();
        let before = f.tree.clone();
        let change = f
            .tree
            .update_profile(f.space_a, Some("Home"), Some("🏠"), FIXED_NOW)
            .unwrap();
        for id in [f.space_a, f.space_b] {
            let s = f.tree.space(id).unwrap();
            assert_eq!(s.profile_name.as_deref(), Some("Home"));
            assert_eq!(s.profile_icon.as_deref(), Some("🏠"));
        }
        let p = &f.tree.profiles()[0];
        assert_eq!(p.icon.glyph, Glyph::Emoji("🏠".into()));
        f.tree.apply(change);
        assert!(f.tree == before);
        assert_eq!(
            f.tree
                .update_profile(Uuid::new_v4(), Some("x"), None, FIXED_NOW),
            Err(TreeError::MissingSpace)
        );
    }

    #[test]
    fn agent_space_belongs_to_no_profile() {
        let mut f = Fixture::new();
        let agent = agent(&mut f);
        let members: Vec<Uuid> = f
            .tree
            .profiles()
            .into_iter()
            .flat_map(|p| p.space_ids)
            .collect();
        assert_eq!(members.len(), 2);
        assert!(f.tree.profile_of_space(agent).is_none());
        assert_eq!(
            f.tree.set_profile(agent, None, None, FIXED_NOW),
            Err(TreeError::MissingSpace)
        );
        assert_eq!(f.tree.store_of(agent), Some(f.space_a));
    }

    #[test]
    fn profile_icon_falls_back_to_person_crop_circle() {
        let mut f = Fixture::new();
        f.tree
            .update_space(f.space_a, None, None, Some("#1E90FF"), FIXED_NOW)
            .unwrap();
        let p = f.tree.profile_of_space(f.space_a).unwrap();
        assert_eq!(p.icon.glyph, Glyph::Symbol("person.crop.circle".into()));
        assert_eq!(p.icon.colour.to_hex(), "#1E90FF");
    }
}
