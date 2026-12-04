//! Merges an `ImportBundle` into a `TabTree`. Idempotent: a tab with the same URL and title, or a
//! folder with the same title, in the same parent is reused, so importing twice adds nothing.

use crate::model::*;
use onyx_core::model::{Item, ItemKind, Parent};
use onyx_core::swift_codable::Date;
use onyx_core::tree::TabTree;
use url::Url;
use uuid::Uuid;

pub const IMPORTED_SPACE: &str = "Imported";
const DEFAULT_ICON: &str = "square.stack";
const DEFAULT_COLOUR: &str = "#7C7C7C";

#[derive(Clone, Debug, Default)]
pub struct ConvertOptions {
    /// Where bookmarks go; `None` means a space named "Imported".
    pub bookmarks_space: Option<Uuid>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConvertedRule {
    pub domain: String,
    pub path_prefix: Option<String>,
    pub space_id: Uuid,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MergeReport {
    pub spaces_created: usize,
    pub tabs: usize,
    pub folders: usize,
    pub skipped: usize,
    pub routing_rules: Vec<ConvertedRule>,
}

pub fn merge_into(
    tree: &mut TabTree,
    bundle: &ImportBundle,
    opts: &ConvertOptions,
    now: Date,
) -> MergeReport {
    let mut report = MergeReport::default();
    let multi = bundle.profiles.len() > 1;
    for profile in &bundle.profiles {
        let mut ids: Vec<(String, Uuid)> = Vec::new();
        for sp in &profile.spaces {
            let id = space_for(
                tree,
                &sp.name,
                sp.icon.as_deref(),
                sp.colour.as_deref(),
                now,
                &mut report,
            );
            ids.push((sp.name.clone(), id));
            add(
                tree,
                Parent::Favorites { space_id: id },
                &sp.favourites,
                now,
                &mut report,
            );
            add(
                tree,
                Parent::Pinned { space_id: id },
                &sp.pinned,
                now,
                &mut report,
            );
            add(
                tree,
                Parent::Tabs { space_id: id },
                &sp.tabs,
                now,
                &mut report,
            );
        }
        if !profile.bookmarks.is_empty() {
            let target = match opts.bookmarks_space.filter(|id| tree.space(*id).is_some()) {
                Some(id) => id,
                None => space_for(tree, IMPORTED_SPACE, None, None, now, &mut report),
            };
            let title = if multi {
                format!("{} bookmarks ({})", bundle.source.name(), profile.name)
            } else {
                format!("{} bookmarks", bundle.source.name())
            };
            add(
                tree,
                Parent::Pinned { space_id: target },
                &[Node::folder(&title, profile.bookmarks.clone())],
                now,
                &mut report,
            );
        }
        for r in &profile.routing_rules {
            if let Some((_, id)) = ids.iter().find(|(n, _)| *n == r.space) {
                report.routing_rules.push(ConvertedRule {
                    domain: r.domain.clone(),
                    path_prefix: r.path_prefix.clone(),
                    space_id: *id,
                });
            } else {
                report.skipped += 1;
            }
        }
    }
    report.skipped += bundle.skipped_routing_rules;
    report
}

fn space_for(
    tree: &mut TabTree,
    name: &str,
    icon: Option<&str>,
    colour: Option<&str>,
    now: Date,
    report: &mut MergeReport,
) -> Uuid {
    if let Some(s) = tree
        .ordered_spaces()
        .into_iter()
        .find(|s| s.name.eq_ignore_ascii_case(name))
    {
        return s.id;
    }
    let id = Uuid::new_v4();
    let after = tree.ordered_spaces().last().map(|s| s.id);
    let name = if name.is_empty() {
        IMPORTED_SPACE
    } else {
        name
    };
    if tree
        .create_space(
            id,
            name,
            icon.unwrap_or(DEFAULT_ICON),
            colour.unwrap_or(DEFAULT_COLOUR),
            after,
            now,
        )
        .is_ok()
    {
        report.spaces_created += 1;
    }
    id
}

fn last_child(tree: &TabTree, parent: &Parent) -> Option<Uuid> {
    tree.children(parent).last().map(|i| i.id)
}

fn existing_tab(tree: &TabTree, parent: &Parent, url: &Url, title: &str) -> bool {
    tree.children(parent).iter().any(|i| matches!(&i.kind, ItemKind::Tab { url: u, page_title } if u == url && page_title == title))
}

fn existing_folder(tree: &TabTree, parent: &Parent, title: &str) -> Option<Uuid> {
    tree.children(parent)
        .into_iter()
        .find(|i: &&Item| i.is_folder() && i.display_title() == title)
        .map(|i| i.id)
}

fn add(tree: &mut TabTree, parent: Parent, nodes: &[Node], now: Date, report: &mut MergeReport) {
    for node in nodes {
        match node {
            Node::Tab {
                url,
                title,
                custom_title,
            } => {
                let Ok(u) = Url::parse(url) else {
                    report.skipped += 1;
                    continue;
                };
                if !is_web_url(url) {
                    report.skipped += 1;
                    continue;
                }
                let title = custom_title
                    .as_deref()
                    .filter(|t| !t.is_empty())
                    .unwrap_or(title);
                if existing_tab(tree, &parent, &u, title) {
                    continue;
                }
                let after = last_child(tree, &parent);
                match tree.create_tab(Uuid::new_v4(), u, title, parent.clone(), after, now) {
                    Ok(_) => report.tabs += 1,
                    Err(_) => report.skipped += 1,
                }
            }
            Node::Folder { title, children } => {
                let id = match existing_folder(tree, &parent, title) {
                    Some(id) => Some(id),
                    None => {
                        let id = Uuid::new_v4();
                        let after = last_child(tree, &parent);
                        tree.create_folder(id, title, parent.clone(), after, None, now)
                            .ok()
                            .inspect(|_| report.folders += 1)
                            .map(|_| id)
                    }
                };
                match id {
                    Some(id) => add(tree, Parent::Folder { item_id: id }, children, now, report),
                    // Too deep for the tree: the tabs stay, in the folder above.
                    None => add(tree, parent.clone(), children, now, report),
                }
            }
        }
    }
}
