//! Crash-test helper: saves a growing tree in a loop until it is killed.
//! Usage: writer <dir>. Prints "ready" once the first save is on disk.

use std::path::PathBuf;

use onyx_core::device::DeviceState;
use onyx_core::model::{Item, ItemKind, Parent};
use onyx_core::order_key::OrderKey;
use onyx_core::tree::TabTree;
use onyx_store::tabs::TabStore;
use url::Url;
use uuid::Uuid;

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1).expect("usage: writer <dir>"));
    let store = TabStore::open(dir);
    let mut tree =
        TabTree::first_launch("Personal", Url::parse("https://example.com").unwrap(), 0.0);
    let space_id = tree.spaces[0].id;
    let device = DeviceState::default();
    store.save(&tree, &device);
    store.flush();
    println!("ready");
    for i in 0u32..=u32::MAX {
        tree.items.push(Item {
            id: Uuid::new_v4(),
            parent: Parent::Tabs { space_id },
            order: OrderKey(format!("V{i}")),
            kind: ItemKind::Tab {
                url: Url::parse(&format!("https://example.com/{i}")).unwrap(),
                page_title: format!("Page {i}"),
            },
            custom_title: None,
            custom_icon: None,
            modified_at: 0.0,
            deleted_at: None,
            live: None,
            origin_space: None,
        });
        store.save(&tree, &device);
        store.flush();
    }
}
