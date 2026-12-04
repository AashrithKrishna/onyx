//! The memory-hungry tab list behind the "sleep memory-hungry tabs" command.
use std::collections::HashSet;

use uuid::Uuid;

use crate::runtime::TabRuntime;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HungryTab {
    pub item: Uuid,
    pub bytes: u64,
    pub shared_with: u32,
    pub pid: u32,
}

/// Awake tabs with a measurement, biggest first (ties by item id).
pub fn hungry_tabs(items: &[Uuid], rt: &dyn TabRuntime) -> Vec<HungryTab> {
    let mut list: Vec<HungryTab> = items
        .iter()
        .filter(|&&item| !rt.is_asleep(item))
        .filter_map(|&item| {
            rt.memory(item).map(|m| HungryTab {
                item,
                bytes: m.bytes,
                shared_with: m.shared_with,
                pid: m.pid,
            })
        })
        .collect();
    list.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.item.cmp(&b.item)));
    list
}

/// Total bytes, counting each process once (tabs in one process report the same footprint).
pub fn total_bytes(list: &[HungryTab]) -> u64 {
    let mut seen = HashSet::new();
    list.iter()
        .filter(|t| seen.insert(t.pid))
        .map(|t| t.bytes)
        .sum()
}

pub fn label(t: &HungryTab) -> String {
    let mb = t.bytes / 1_000_000;
    match t.shared_with {
        0 => format!("{mb} MB"),
        1 => format!("{mb} MB · shared with 1 tab"),
        n => format!("{mb} MB · shared with {n} tabs"),
    }
}

/// Sleeps each tab; returns how many the runtime accepted.
pub fn sleep_these(list: &[HungryTab], rt: &mut dyn TabRuntime) -> usize {
    list.iter().filter(|t| rt.sleep(t.item)).count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::MemoryUse;
    use std::collections::HashMap;

    #[derive(Default)]
    struct Fake {
        mem: HashMap<Uuid, MemoryUse>,
        asleep: HashSet<Uuid>,
        protected: HashSet<Uuid>,
    }
    impl TabRuntime for Fake {
        fn is_asleep(&self, i: Uuid) -> bool {
            self.asleep.contains(&i)
        }
        fn memory(&self, i: Uuid) -> Option<MemoryUse> {
            self.mem.get(&i).copied()
        }
        fn sleep(&mut self, i: Uuid) -> bool {
            !self.protected.contains(&i) && self.asleep.insert(i)
        }
    }

    fn mu(mb: u64, pid: u32, shared_with: u32) -> MemoryUse {
        MemoryUse {
            bytes: mb * 1_000_000,
            pid,
            shared_with,
        }
    }

    #[test]
    fn hungry_sorted_desc_skips_asleep_and_unmeasured() {
        let ids: Vec<Uuid> = (0..4).map(|_| Uuid::new_v4()).collect();
        let mut f = Fake::default();
        f.mem.insert(ids[0], mu(100, 1, 0));
        f.mem.insert(ids[1], mu(300, 2, 0));
        f.mem.insert(ids[2], mu(900, 3, 0)); // asleep
        f.asleep.insert(ids[2]);
        // ids[3] has no measurement
        let list = hungry_tabs(&ids, &f);
        assert_eq!(
            list.iter().map(|t| t.item).collect::<Vec<_>>(),
            vec![ids[1], ids[0]]
        );
    }

    #[test]
    fn equal_bytes_break_ties_by_item_id() {
        let mut ids = [Uuid::new_v4(), Uuid::new_v4()];
        let mut f = Fake::default();
        for (n, id) in ids.iter().enumerate() {
            f.mem.insert(*id, mu(50, n as u32, 0));
        }
        ids.sort();
        let list = hungry_tabs(&[ids[1], ids[0]], &f);
        assert_eq!(list[0].item, ids[0]);
    }

    #[test]
    fn shared_process_counted_once_in_total() {
        let (a, b, c) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let mut f = Fake::default();
        f.mem.insert(a, mu(280, 7, 1));
        f.mem.insert(b, mu(280, 7, 1));
        f.mem.insert(c, mu(100, 8, 0));
        let list = hungry_tabs(&[a, b, c], &f);
        assert_eq!(total_bytes(&list), 380_000_000);
    }

    #[test]
    fn label_for_shared_and_single() {
        let t = |shared_with| HungryTab {
            item: Uuid::nil(),
            bytes: 280_000_000,
            shared_with,
            pid: 1,
        };
        assert_eq!(label(&t(0)), "280 MB");
        assert_eq!(label(&t(1)), "280 MB · shared with 1 tab");
        assert_eq!(label(&t(2)), "280 MB · shared with 2 tabs");
    }

    #[test]
    fn sleep_these_counts_only_accepted() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let mut f = Fake::default();
        f.mem.insert(a, mu(10, 1, 0));
        f.mem.insert(b, mu(20, 2, 0));
        f.protected.insert(b);
        let list = hungry_tabs(&[a, b], &f);
        assert_eq!(sleep_these(&list, &mut f), 1);
        assert!(f.is_asleep(a) && !f.is_asleep(b));
    }
}
