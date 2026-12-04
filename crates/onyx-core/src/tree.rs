//! STUB for Task 3 only: Task 2 owns the real `TabTree` (queries, intents, undo, repair).
//! The orchestrator replaces this file with Task 2's when the branches merge. Only the
//! surface `onyx-store` consumes lives here: the two fields, `first_launch` and `repair`.

use url::Url;
use uuid::Uuid;

use crate::model::{Item, ItemKind, Parent, SpaceRecord};
use crate::order_key::OrderKey;
use crate::swift_codable::Date;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TabTree {
    pub spaces: Vec<SpaceRecord>,
    pub items: Vec<Item>,
}

impl TabTree {
    /// One space and one tab on `home`.
    pub fn first_launch(space_name: &str, home: Url, now: Date) -> TabTree {
        let space_id = Uuid::new_v4();
        let space = SpaceRecord {
            id: space_id,
            name: space_name.to_string(),
            icon: "house".into(),
            accent_hex: "#7C7C7C".into(),
            order: OrderKey("V".into()),
            modified_at: now,
            deleted_at: None,
            data_store_id: None,
            profile_name: None,
            theme: None,
        };
        let tab = Item {
            id: Uuid::new_v4(),
            parent: Parent::Tabs { space_id },
            order: OrderKey("V".into()),
            kind: ItemKind::Tab {
                url: home,
                page_title: "New tab".into(),
            },
            custom_title: None,
            modified_at: now,
            deleted_at: None,
            live: None,
        };
        TabTree {
            spaces: vec![space],
            items: vec![tab],
        }
    }

    /// Returns whether anything needed fixing. The stub fixes nothing.
    pub fn repair(&mut self, _now: Date) -> bool {
        false
    }
}
