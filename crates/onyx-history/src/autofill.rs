//! Inline host completion. Ported from Nook's `AutofillRanking`.

use crate::{HistoryDb, Result};
use rusqlite::params;
use std::collections::HashMap;

/// Visits summed across every page of a host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostStat {
    pub visits: u32,
    pub last_visited: i64,
}

/// Nook indexes the 10 000 most visited rows.
const INDEX_ROWS: i64 = 10_000;

/// Two characters minimum, and nothing that is already a path or a multi-word search.
pub fn is_usable(prefix: &str) -> bool {
    prefix.chars().count() >= 2 && !prefix.contains(' ') && !prefix.contains('/')
}

/// Bare host of a stored URL, lowercased with `www.` dropped.
pub fn host_for(url: &str) -> Option<String> {
    crate::url_utils::host_of(url)
}

pub fn aggregate(rows: &[(String, u32, i64)]) -> HashMap<String, HostStat> {
    let mut hosts: HashMap<String, HostStat> = HashMap::new();
    for (url, visits, at) in rows {
        let Some(h) = host_for(url) else { continue };
        let s = hosts.entry(h).or_insert(HostStat {
            visits: 0,
            last_visited: i64::MIN,
        });
        s.visits += (*visits).max(1);
        s.last_visited = s.last_visited.max(*at);
    }
    hosts
}

/// Host with the most visits among those starting with `prefix`, most recent breaking a tie, then
/// the alphabetically first so the answer never depends on hash order.
pub fn best_host(
    hosts: &HashMap<String, HostStat>,
    prefix: &str,
    min_visits: u32,
) -> Option<String> {
    let needle = prefix.to_lowercase();
    // Hosts are indexed without `www.`, so the typed prefix drops it too; `www.` alone is empty.
    let needle = needle.strip_prefix("www.").unwrap_or(&needle);
    if !is_usable(needle) {
        return None;
    }
    hosts
        .iter()
        .filter(|(h, s)| h.starts_with(needle) && s.visits >= min_visits)
        .max_by(|(ha, a), (hb, b)| {
            a.visits
                .cmp(&b.visits)
                .then(a.last_visited.cmp(&b.last_visited))
                .then(hb.cmp(ha))
        })
        .map(|(h, _)| h.clone())
}

impl HistoryDb {
    pub fn host_stats(&self) -> Result<HashMap<String, HostStat>> {
        let mut st = self.conn.prepare_cached(
            "SELECT url,visit_count,last_visit FROM history WHERE profile=?1
             ORDER BY visit_count DESC, last_visit DESC LIMIT ?2",
        )?;
        let rows: Vec<(String, u32, i64)> = st
            .query_map(params![self.profile, INDEX_ROWS], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?
            .collect::<std::result::Result<_, _>>()?;
        Ok(aggregate(&rows))
    }

    /// Builds the index per call. Callers that type at keystroke rate should hold `host_stats()`
    /// and call `best_host` on it.
    pub fn autofill_host(&self, prefix: &str, min_visits: u32) -> Result<Option<String>> {
        if !is_usable(prefix) {
            return Ok(None);
        }
        Ok(best_host(&self.host_stats()?, prefix, min_visits))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Visit;

    fn rows(r: &[(&str, u32, i64)]) -> HashMap<String, HostStat> {
        aggregate(
            &r.iter()
                .map(|(u, v, t)| (u.to_string(), *v, *t))
                .collect::<Vec<_>>(),
        )
    }

    #[test]
    fn best_host_sums_visits_across_a_host() {
        let h = rows(&[
            ("https://a.test/1", 1, 1),
            ("https://a.test/2", 1, 2),
            ("https://b.test/", 1, 9),
        ]);
        assert_eq!(h["a.test"].visits, 2);
        assert_eq!(best_host(&h, "a.", 2).as_deref(), Some("a.test"));
    }

    #[test]
    fn root_visited_twice_beats_deep_page_visited_twice() {
        let h = rows(&[
            ("https://news.test/", 1, 1),
            ("https://news.test/a", 1, 2),
            ("https://nest.test/deep", 2, 3),
        ]);
        // news.test: 2 visits at t=2; nest.test: 2 visits at t=3 -> recency wins the tie.
        assert_eq!(best_host(&h, "ne", 2).as_deref(), Some("nest.test"));
        let h = rows(&[
            ("https://news.test/", 2, 1),
            ("https://news.test/a", 1, 2),
            ("https://nest.test/deep", 2, 3),
        ]);
        assert_eq!(best_host(&h, "ne", 2).as_deref(), Some("news.test"));
    }

    #[test]
    fn tie_breaks_on_recency_then_name() {
        let h = rows(&[("https://aa.test/", 2, 5), ("https://ab.test/", 2, 9)]);
        assert_eq!(best_host(&h, "a", 2), None, "one char is unusable");
        assert_eq!(best_host(&h, "aa", 2).as_deref(), Some("aa.test"));
        let h = rows(&[("https://abx.test/", 2, 9), ("https://aby.test/", 2, 9)]);
        assert_eq!(best_host(&h, "ab", 2).as_deref(), Some("abx.test"));
    }

    #[test]
    fn unusable_prefixes_and_min_visits() {
        let h = rows(&[("https://example.test/", 5, 1)]);
        for p in ["e", "ex ample", "example.test/x", ""] {
            assert_eq!(best_host(&h, p, 1), None, "{p}");
        }
        assert_eq!(best_host(&h, "ex", 6), None);
        assert_eq!(best_host(&h, "EX", 5).as_deref(), Some("example.test"));
    }

    #[test]
    fn www_dropped() {
        let h = rows(&[("https://www.Example.test/", 3, 1)]);
        assert_eq!(best_host(&h, "exa", 2).as_deref(), Some("example.test"));
        assert_eq!(best_host(&h, "www", 2), None);
        assert_eq!(best_host(&h, "www.exa", 2).as_deref(), Some("example.test"));
        assert_eq!(best_host(&h, "www.", 2), None);
        assert_eq!(
            best_host(&h, "www.e", 2),
            None,
            "one char after www. is unusable"
        );
    }

    #[test]
    fn db_autofill_uses_stored_visits() {
        let mut d = HistoryDb::open_in_memory("p").unwrap();
        for i in 0..3 {
            d.record_visit(
                &Visit {
                    url: "https://www.shop.test/a",
                    title: "s",
                    at: i,
                },
                false,
            )
            .unwrap();
        }
        assert_eq!(
            d.autofill_host("sh", 2).unwrap().as_deref(),
            Some("shop.test")
        );
        assert_eq!(d.autofill_host("sh", 4).unwrap(), None);
    }
}
