//! The Library's history view: filters, sorts, grouping, "forget this site" and clear by range.
//! Sorts, ranges and labels follow Zen's `ZenLibraryHistorySection`.

use std::collections::BTreeMap;

use rusqlite::params;

use crate::db::{contains_ci, drop_orphans, row};
use crate::url_utils::host_of;
use crate::{HistoryDb, HistoryRow, Result};

const HOUR: i64 = 3_600;
const DAY: i64 = 86_400;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HistorySort {
    #[default]
    Date,
    Site,
    MostVisited,
    LastVisited,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum When {
    Today,
    Week,
    Month,
    /// The whole 100-day retention.
    #[default]
    All,
}

impl When {
    /// The earliest `last_visit` shown, or `None` for everything.
    pub fn since(self, now: i64, utc_offset: i32) -> Option<i64> {
        match self {
            When::Today => Some(local_midnight(now, utc_offset)),
            When::Week => Some(now - 7 * DAY),
            When::Month => Some(now - 30 * DAY),
            When::All => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HistoryQuery {
    pub search: String,
    pub when: When,
    pub sort: HistorySort,
    pub limit: usize,
    pub offset: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClearRange {
    LastHour,
    Last12Hours,
    Today,
    LastWeek,
    LastMonth,
    All,
}

impl ClearRange {
    pub const ALL: [ClearRange; 6] = [
        ClearRange::LastHour,
        ClearRange::Last12Hours,
        ClearRange::Today,
        ClearRange::LastWeek,
        ClearRange::LastMonth,
        ClearRange::All,
    ];

    /// The half-open range `[from, to)` of `last_visit` this clears.
    pub fn bounds(&self, now: i64, utc_offset: i32) -> (i64, i64) {
        match self {
            ClearRange::LastHour => (now - HOUR, now),
            ClearRange::Last12Hours => (now - 12 * HOUR, now),
            ClearRange::Today => (local_midnight(now, utc_offset), now),
            ClearRange::LastWeek => (now - 7 * DAY, now),
            ClearRange::LastMonth => (now - 30 * DAY, now),
            ClearRange::All => (i64::MIN, i64::MAX),
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            ClearRange::LastHour => "Last hour",
            ClearRange::Last12Hours => "Last 12 hours",
            ClearRange::Today => "Today",
            ClearRange::LastWeek => "Last 7 days",
            ClearRange::LastMonth => "Last 30 days",
            ClearRange::All => "All history",
        }
    }
}

/// The start of `now`'s local day, for a zone `utc_offset` seconds east of UTC.
// shortcut: one offset for the whole range; a DST change inside "today" is off by up to an hour at
// most once a year, upgrade to tz rules if anyone notices.
pub fn local_midnight(now: i64, utc_offset: i32) -> i64 {
    let off = i64::from(utc_offset);
    (now + off).div_euclid(DAY) * DAY - off
}

impl HistoryDb {
    /// Every search word must appear in the title or URL; then the sort, then `limit`/`offset`.
    pub fn query(&self, q: &HistoryQuery, now: i64, utc_offset: i32) -> Result<Vec<HistoryRow>> {
        let since = q.when.since(now, utc_offset).unwrap_or(i64::MIN);
        let order = match q.sort {
            HistorySort::MostVisited => "visit_count DESC, last_visit DESC, id DESC",
            _ => "last_visit DESC, id DESC",
        };
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT id,url,title,visit_count,first_visit,last_visit FROM history
             WHERE profile=?1 AND last_visit >= ?2 ORDER BY {order}"
        ))?;
        let words: Vec<String> = q.search.split_whitespace().map(str::to_lowercase).collect();
        let mut rows = st.query(params![self.profile, since])?;
        let mut out = Vec::new();
        // Site order needs every match before it can page; the others stop once the page is full.
        let wanted = match q.sort {
            HistorySort::Site => usize::MAX,
            _ => q.offset.saturating_add(q.limit),
        };
        while out.len() < wanted {
            let Some(r) = rows.next()? else { break };
            let r = row(r)?;
            if words
                .iter()
                .all(|w| contains_ci(&r.title, w) || contains_ci(&r.url, w))
            {
                out.push(r);
            }
        }
        if q.sort == HistorySort::Site {
            // Stable: within a host the rows stay newest first.
            out.sort_by_cached_key(|r| host_of(&r.url).unwrap_or_default());
        }
        Ok(out.into_iter().skip(q.offset).take(q.limit).collect())
    }

    /// Clears the range, with the page text and learner rows of the pages it removes.
    pub fn clear(&mut self, range: ClearRange, now: i64, utc_offset: i32) -> Result<usize> {
        let (from, to) = range.bounds(now, utc_offset);
        let tx = self.conn.transaction()?;
        let n = tx.execute(
            "DELETE FROM history WHERE profile=?1 AND last_visit >= ?2 AND last_visit < ?3",
            params![self.profile, from, to],
        )?;
        drop_orphans(&tx, &self.profile)?;
        drop_orphan_learner(&tx, &self.profile)?;
        tx.commit()?;
        self.scrub_log();
        Ok(n)
    }

    /// Zen's "Forget about this site": `host` and its subdomains, not lookalikes.
    pub fn delete_host(&mut self, host: &str) -> Result<usize> {
        let host = host.trim_start_matches("www.").to_lowercase();
        let suffix = format!(".{host}");
        let tx = self.conn.transaction()?;
        let ids: Vec<i64> = {
            let mut st = tx.prepare("SELECT id,url FROM history WHERE profile=?1")?;
            let rows = st.query_map(params![self.profile], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
            })?;
            let mut ids = Vec::new();
            for r in rows {
                let (id, url) = r?;
                if host_of(&url).is_some_and(|h| h == host || h.ends_with(&suffix)) {
                    ids.push(id);
                }
            }
            ids
        };
        for id in &ids {
            tx.execute("DELETE FROM history WHERE id=?1", params![id])?;
        }
        drop_orphans(&tx, &self.profile)?;
        drop_orphan_learner(&tx, &self.profile)?;
        tx.commit()?;
        self.scrub_log();
        Ok(ids.len())
    }
}

/// Learner rows for history results (`hist:<url>`) never outlive their history row.
fn drop_orphan_learner(tx: &rusqlite::Connection, profile: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM learner WHERE profile=?1 AND result LIKE 'hist:%'
         AND substr(result,6) NOT IN (SELECT url FROM history WHERE profile=?1)",
        params![profile],
    )?;
    Ok(())
}

/// Rows by local day, newest day first; each day keeps the rows' order.
pub fn group_by_day(rows: &[HistoryRow], utc_offset: i32) -> Vec<(i64, Vec<&HistoryRow>)> {
    let mut days: BTreeMap<i64, Vec<&HistoryRow>> = BTreeMap::new();
    for r in rows {
        days.entry(local_midnight(r.last_visit, utc_offset))
            .or_default()
            .push(r);
    }
    days.into_iter().rev().collect()
}

/// Rows by host A–Z, `www.` dropped; each host keeps the rows' order.
pub fn group_by_site(rows: &[HistoryRow]) -> Vec<(String, Vec<&HistoryRow>)> {
    let mut sites: BTreeMap<String, Vec<&HistoryRow>> = BTreeMap::new();
    for r in rows {
        sites
            .entry(host_of(&r.url).unwrap_or_default())
            .or_default()
            .push(r);
    }
    sites.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Visit;

    const NOW: i64 = 1_800_000_000;

    fn db() -> HistoryDb {
        HistoryDb::open_in_memory("p1").unwrap()
    }
    fn visit(d: &mut HistoryDb, url: &str, title: &str, at: i64) {
        d.record_visit(&Visit { url, title, at }, false).unwrap();
    }
    fn urls(rows: &[HistoryRow]) -> Vec<&str> {
        rows.iter().map(|r| r.url.as_str()).collect()
    }
    fn q(search: &str, when: When, sort: HistorySort) -> HistoryQuery {
        HistoryQuery {
            search: search.into(),
            when,
            sort,
            limit: 100,
            offset: 0,
        }
    }
    fn all(d: &HistoryDb) -> Vec<HistoryRow> {
        d.query(&q("", When::All, HistorySort::Date), NOW, 0)
            .unwrap()
    }

    #[test]
    fn clear_last_hour_keeps_older_rows() {
        let mut d = db();
        visit(&mut d, "https://new.example.test/", "n", NOW - 59 * 60);
        visit(&mut d, "https://old.example.test/", "o", NOW - 61 * 60);
        assert_eq!(d.clear(ClearRange::LastHour, NOW, 0).unwrap(), 1);
        assert_eq!(urls(&all(&d)), ["https://old.example.test/"]);
    }

    fn check_today(offset: i32) {
        let mut d = db();
        let midnight = local_midnight(NOW, offset);
        assert!(midnight <= NOW && NOW - midnight < DAY);
        assert_eq!((midnight + i64::from(offset)) % DAY, 0);
        visit(&mut d, "https://after.example.test/", "a", midnight);
        visit(&mut d, "https://before.example.test/", "b", midnight - 1);
        assert_eq!(d.clear(ClearRange::Today, NOW, offset).unwrap(), 1);
        assert_eq!(urls(&all(&d)), ["https://before.example.test/"]);
    }

    #[test]
    fn clear_today_uses_local_midnight_east_of_utc() {
        check_today(19_800);
    }

    #[test]
    fn clear_today_uses_local_midnight_west_of_utc() {
        check_today(-25_200);
    }

    #[test]
    fn clear_all_leaves_no_page_text_or_learner_rows() {
        let mut d = db();
        visit(&mut d, "https://a.example.test/", "a", NOW - 10);
        d.record_page_text(
            "https://a.example.test/",
            "a",
            "body words",
            NOW - 10,
            false,
        )
        .unwrap();
        d.record_choice("a", "hist:https://a.example.test/", &[], NOW, false)
            .unwrap();
        d.clear(ClearRange::All, NOW, 0).unwrap();
        for table in ["history", "pages", "learner"] {
            assert_eq!(d.count(table), 0, "{table}");
        }
    }

    #[test]
    fn clear_range_never_touches_other_profiles() {
        let dir = crate::db::tests::tempdir();
        let path = dir.join("h.db");
        let mut p1 = HistoryDb::open(&path, "p1").unwrap();
        let mut p2 = HistoryDb::open(&path, "p2").unwrap();
        visit(&mut p1, "https://a.example.test/", "a", NOW - 10);
        visit(&mut p2, "https://b.example.test/", "b", NOW - 10);
        p1.clear(ClearRange::All, NOW, 0).unwrap();
        assert!(all(&p1).is_empty());
        assert_eq!(all(&p2).len(), 1);
    }

    #[test]
    fn query_when_week_filters() {
        let mut d = db();
        visit(&mut d, "https://new.example.test/", "n", NOW - 6 * DAY);
        visit(&mut d, "https://old.example.test/", "o", NOW - 8 * DAY);
        let rows = d
            .query(&q("", When::Week, HistorySort::Date), NOW, 0)
            .unwrap();
        assert_eq!(urls(&rows), ["https://new.example.test/"]);
    }

    #[test]
    fn query_sort_most_visited() {
        let mut d = db();
        visit(&mut d, "https://once.example.test/", "o", NOW - 1);
        for i in 0..3 {
            visit(&mut d, "https://often.example.test/", "f", NOW - 100 - i);
        }
        let rows = d
            .query(&q("", When::All, HistorySort::MostVisited), NOW, 0)
            .unwrap();
        assert_eq!(
            urls(&rows),
            ["https://often.example.test/", "https://once.example.test/"]
        );
    }

    #[test]
    fn query_sort_site_groups_hosts() {
        let mut d = db();
        visit(&mut d, "https://b.example.test/1", "b1", NOW - 1);
        visit(&mut d, "https://a.example.test/1", "a1", NOW - 2);
        visit(&mut d, "https://b.example.test/2", "b2", NOW - 3);
        visit(&mut d, "https://www.a.example.test/2", "a2", NOW - 4);
        let rows = d
            .query(&q("", When::All, HistorySort::Site), NOW, 0)
            .unwrap();
        assert_eq!(
            urls(&rows),
            [
                "https://a.example.test/1",
                "https://www.a.example.test/2",
                "https://b.example.test/1",
                "https://b.example.test/2",
            ]
        );
    }

    #[test]
    fn query_search_needs_every_word() {
        let mut d = db();
        visit(&mut d, "https://a.example.test/", "Rust book", NOW - 1);
        visit(&mut d, "https://b.example.test/", "Rust", NOW - 2);
        let rows = d
            .query(&q("rust BOOK", When::All, HistorySort::Date), NOW, 0)
            .unwrap();
        assert_eq!(urls(&rows), ["https://a.example.test/"]);
    }

    #[test]
    fn query_paginates() {
        let mut d = db();
        for i in 0..5 {
            visit(&mut d, &format!("https://{i}.example.test/"), "t", NOW - i);
        }
        let mut query = q("", When::All, HistorySort::Date);
        query.limit = 2;
        query.offset = 2;
        let rows = d.query(&query, NOW, 0).unwrap();
        assert_eq!(
            urls(&rows),
            ["https://2.example.test/", "https://3.example.test/"]
        );
        query.sort = HistorySort::Site;
        assert_eq!(d.query(&query, NOW, 0).unwrap().len(), 2);
    }

    #[test]
    fn delete_host_removes_subdomains_not_lookalikes() {
        let mut d = db();
        visit(&mut d, "https://example.test/", "e", NOW - 1);
        visit(&mut d, "https://a.example.test/", "a", NOW - 2);
        visit(&mut d, "https://notexample.test/", "n", NOW - 3);
        assert_eq!(d.delete_host("example.test").unwrap(), 2);
        assert_eq!(urls(&all(&d)), ["https://notexample.test/"]);
    }

    #[test]
    fn group_by_day_orders_newest_first() {
        let mut d = db();
        visit(&mut d, "https://a.example.test/", "a", NOW);
        visit(&mut d, "https://b.example.test/", "b", NOW - DAY);
        visit(&mut d, "https://c.example.test/", "c", NOW - 10);
        let rows = all(&d);
        let days = group_by_day(&rows, 0);
        assert_eq!(days.len(), 2);
        assert!(days[0].0 > days[1].0);
        assert_eq!(days[0].1.len(), 2);
        assert_eq!(days[1].1[0].url, "https://b.example.test/");
    }

    #[test]
    fn group_by_site_drops_www() {
        let mut d = db();
        visit(&mut d, "https://www.b.example.test/", "b", NOW);
        visit(&mut d, "https://b.example.test/x", "b", NOW - 1);
        visit(&mut d, "https://a.example.test/", "a", NOW - 2);
        let rows = all(&d);
        let sites: Vec<_> = group_by_site(&rows)
            .into_iter()
            .map(|(h, rs)| (h, rs.len()))
            .collect();
        assert_eq!(
            sites,
            [
                ("a.example.test".to_string(), 1),
                ("b.example.test".to_string(), 2)
            ]
        );
    }

    #[test]
    fn private_visit_never_appears_in_query() {
        let mut d = db();
        let v = Visit {
            url: "https://secret.example.test/",
            title: "s",
            at: NOW - 1,
        };
        d.record_visit(&v, true).unwrap();
        assert!(all(&d).is_empty());
    }
}
