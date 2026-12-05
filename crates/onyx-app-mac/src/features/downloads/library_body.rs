//! The Library's Downloads section: the same rows as the popover, grouped by day, with a
//! search over name and host, "Clear all", and the empty state.

use onyx_downloads::list::Item;

/// Items whose name or host contains every word of `query` (case-insensitive).
pub fn matches(item: &Item, query: &str) -> bool {
    let hay = format!(
        "{} {}",
        item.name.to_lowercase(),
        item.url.host_str().unwrap_or_default().to_lowercase()
    );
    query
        .to_lowercase()
        .split_whitespace()
        .all(|w| hay.contains(w))
}

/// `items` (newest first) filtered by `query`, then grouped by local day, newest day first.
/// Each group is the day's midnight (Unix seconds) and its items.
pub fn group_by_day<'a>(items: &'a [Item], query: &str, utc_offset: i32) -> Vec<(i64, Vec<&'a Item>)> {
    let mut groups: Vec<(i64, Vec<&Item>)> = Vec::new();
    for i in items.iter().filter(|i| matches(i, query)) {
        let day = onyx_history::local_midnight(i.started as i64, utc_offset);
        match groups.last_mut() {
            Some((d, v)) if *d == day => v.push(i),
            _ => groups.push((day, vec![i])),
        }
    }
    groups
}

pub const CLEAR_ALL_TITLE: &str = "Clear all downloads?";
pub const CLEAR_ALL_DETAIL: &str =
    "This clears the list only. The files stay where they are, and this can't be undone.";

/// "Clear all" always asks first.
pub fn clear_all_needs_confirmation() -> bool {
    true
}

// MARK: - The rows

use std::path::Path;

use objc2_app_kit::{NSStackView, NSTextField};
use objc2_foundation::NSString;

use super::popover::{self, RowCtx};
use super::{perform, store_io};
use crate::context::AppContext;
use crate::features::boosts::fn_target::FnTarget;

/// Fills `list` with the day headings and rows for `query`. Returns whether the list has any
/// download at all (for the empty state). `day_title` is the Library's own day wording.
pub fn fill(
    cx: &AppContext,
    list: &NSStackView,
    target: &FnTarget,
    query: &str,
    day_title: &dyn Fn(i64) -> String,
    utc_offset: i32,
) -> bool {
    let mtm = cx.mtm;
    for v in list.arrangedSubviews().iter() {
        list.removeArrangedSubview(&v);
        v.removeFromSuperview();
    }
    let items = store_io::items();
    let (needs, trashed) =
        store_io::with(|m| (m.needs_check.clone(), m.trashed.clone())).unwrap_or_default();
    for (day, group) in group_by_day(&items, query, utc_offset) {
        let heading = NSTextField::labelWithString(&NSString::from_str(&day_title(day)), mtm);
        heading.setFont(Some(&cx.typography.font(12.0, true)));
        list.addArrangedSubview(&heading);
        for item in group {
            let ctx = RowCtx {
                exists: item.path.as_deref().is_some_and(Path::exists),
                trashed: trashed.contains(&item.id),
                needs_check: needs.contains(&item.id),
                eta: store_io::with(|m| m.list.eta(item.id, store_io::now())).flatten(),
            };
            list.addArrangedSubview(&popover::row_view(mtm, target, item, &ctx, perform));
        }
    }
    !items.is_empty()
}

/// Asks, then clears every finished download from the list (the files stay).
pub fn confirm_clear_all(cx: &AppContext) {
    use objc2_app_kit::{NSAlert, NSAlertFirstButtonReturn};
    if !clear_all_needs_confirmation() {
        return;
    }
    let mtm = cx.mtm;
    let a = NSAlert::new(cx.mtm);
    a.setMessageText(&NSString::from_str(CLEAR_ALL_TITLE));
    a.setInformativeText(&NSString::from_str(CLEAR_ALL_DETAIL));
    a.addButtonWithTitle(&NSString::from_str("Clear all"));
    a.addButtonWithTitle(&NSString::from_str("Cancel"));
    crate::features::window::sheet::alert(&a, mtm, |response| {
        if response == NSAlertFirstButtonReturn {
            store_io::with(|m| m.list.clear_finished());
            store_io::schedule_save();
            super::refresh();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_downloads::list::State;
    use url::Url;
    use uuid::Uuid;

    fn item(name: &str, host: &str, started: f64) -> Item {
        Item {
            id: Uuid::new_v4(),
            url: Url::parse(&format!("https://{host}/f")).unwrap(),
            name: name.into(),
            path: None,
            received: 1,
            total: Some(1),
            state: State::Done,
            started,
            finished: None,
            private: false,
            quarantined: None,
        }
    }

    #[test]
    fn library_body_groups_by_day_and_searches_name_and_host() {
        let day = 86_400.0;
        // Newest first, as the list gives them.
        let items = vec![
            item("report.pdf", "files.example.com", 3.0 * day + 100.0),
            item("photo.jpg", "cdn.photos.test", 3.0 * day + 50.0),
            item("old.zip", "files.example.com", day + 5.0),
        ];
        let g = group_by_day(&items, "", 0);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].1.len(), 2);
        assert_eq!(g[1].1[0].name, "old.zip");
        // By name, by host, by two words, and nothing.
        assert_eq!(group_by_day(&items, "photo", 0).len(), 1);
        assert_eq!(group_by_day(&items, "example", 0).iter().map(|(_, v)| v.len()).sum::<usize>(), 2);
        assert_eq!(group_by_day(&items, "report example", 0).iter().map(|(_, v)| v.len()).sum::<usize>(), 1);
        assert!(group_by_day(&items, "zzz", 0).is_empty());
        // A time zone moves the day boundary.
        let late = vec![item("a", "a.test", day - 60.0)];
        assert_eq!(group_by_day(&late, "", 0)[0].0, 0);
        assert_eq!(group_by_day(&late, "", 2 * 3600)[0].0, day as i64 - 2 * 3600);
    }

    #[test]
    fn clear_all_requires_confirmation() {
        assert!(clear_all_needs_confirmation());
        assert!(CLEAR_ALL_DETAIL.contains("can't be undone"));
    }
}
