//! Visited pages' text in SQLite FTS5, one row per (profile, URL). Ported from `HistoryTextIndex`.

use crate::{HistoryDb, Result};
use rusqlite::params;

/// Technical-plan §3: page text is capped at 50 KB per page.
pub const PAGE_TEXT_CAP: usize = 50 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageMatch {
    pub url: String,
    pub title: String,
    pub snippet: String,
    /// Where choosing it goes: `url`, or `url` scrolled to the passage that matched.
    pub open_url: String,
}

/// Each word as a quoted prefix term, so no FTS5 operator or quote in the query can reach the parser.
fn match_expression(query: &str) -> Option<String> {
    let terms: Vec<String> = query
        .split_whitespace()
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .map(|w| format!("\"{}\"*", w.replace('"', "\"\"")))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

fn truncate_on_char_boundary(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

impl HistoryDb {
    /// Stores the page text for a URL that has a history row. `Ok(false)` when private, when the URL
    /// is not in history, or when it is not http(s).
    pub fn record_page_text(
        &mut self,
        url: &str,
        title: &str,
        body: &str,
        at: i64,
        private: bool,
    ) -> Result<bool> {
        let web = url::Url::parse(url).is_ok_and(|u| {
            matches!(u.scheme(), "http" | "https")
                && u.host_str().is_some_and(crate::url_utils::is_public_host)
        });
        if private || !web {
            return Ok(false);
        }
        let body = truncate_on_char_boundary(body, PAGE_TEXT_CAP);
        // The parent check and the write are one statement, so a concurrent delete cannot orphan text.
        let n = self.conn.execute(
            "INSERT INTO pages(profile,url,title,body,visited_at)
             SELECT ?1,?2,?3,?4,?5 WHERE EXISTS(SELECT 1 FROM history WHERE profile=?1 AND url=?2)
             ON CONFLICT(profile,url) DO UPDATE SET title=excluded.title, body=excluded.body, visited_at=excluded.visited_at",
            params![self.profile, url, title, body, at],
        )?;
        Ok(n > 0)
    }

    /// Forgets every saved page text (history rows stay). Returns the pages removed.
    pub fn clear_page_text(&mut self) -> Result<usize> {
        Ok(self
            .conn
            .execute("DELETE FROM pages WHERE profile=?1", params![self.profile])?)
    }

    /// Pages whose title or text holds every word as a prefix, best bm25 first (title weighted), then newest.
    pub fn search_page_text(&self, query: &str, limit: usize) -> Result<Vec<PageMatch>> {
        let Some(m) = match_expression(query) else {
            return Ok(vec![]);
        };
        let mut st = self.conn.prepare_cached(
            "SELECT p.url, p.title, snippet(page_fts,-1,'','','…',12)
             FROM page_fts CROSS JOIN pages p ON p.id = page_fts.rowid
             WHERE page_fts MATCH ?1 AND p.profile = ?2
             ORDER BY bm25(page_fts, 5.0, 1.0), p.visited_at DESC LIMIT ?3",
        )?;
        let rows = st.query_map(params![m, self.profile, limit as i64], |r| {
            let url: String = r.get(0)?;
            Ok(PageMatch {
                open_url: url.clone(),
                url,
                title: r.get(1)?,
                snippet: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RETENTION_DAYS, Visit};

    fn db_with(urls: &[&str]) -> HistoryDb {
        let mut d = HistoryDb::open_in_memory("p").unwrap();
        for (i, u) in urls.iter().enumerate() {
            d.record_visit(
                &Visit {
                    url: u,
                    title: "t",
                    at: 100 + i as i64,
                },
                false,
            )
            .unwrap();
        }
        d
    }

    #[test]
    fn clearing_page_text_keeps_history() {
        let mut d = db_with(&["https://a.test/"]);
        d.record_page_text("https://a.test/", "t", "findable words", 200, false)
            .unwrap();
        assert_eq!(d.search_page_text("findable", 5).unwrap().len(), 1);
        assert_eq!(d.clear_page_text().unwrap(), 1);
        assert!(d.search_page_text("findable", 5).unwrap().is_empty());
        assert_eq!(d.count("history"), 1);
    }

    #[test]
    fn body_is_cut_to_50kb_on_char_boundary() {
        let mut d = db_with(&["https://a.test/"]);
        let body = "é".repeat(PAGE_TEXT_CAP); // 2 bytes each
        assert!(
            d.record_page_text("https://a.test/", "t", &body, 1, false)
                .unwrap()
        );
        let n: i64 = d
            .conn
            .query_row("SELECT length(CAST(body AS BLOB)) FROM pages", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert!(n as usize <= PAGE_TEXT_CAP && n > 0);
        let s: String = d
            .conn
            .query_row("SELECT body FROM pages", [], |r| r.get(0))
            .unwrap();
        assert!(s.chars().all(|c| c == 'é'));
    }

    #[test]
    fn fts_operators_in_query_are_literal() {
        let mut d = db_with(&["https://a.test/"]);
        d.record_page_text(
            "https://a.test/",
            "Cats and dogs",
            "plain body about cats",
            1,
            false,
        )
        .unwrap();
        for q in [
            "AND",
            "\"",
            "cats OR",
            "NEAR(",
            "-cats",
            "cats*",
            "(((",
            "title:cats",
            "'; DROP TABLE pages; --",
        ] {
            d.search_page_text(q, 5)
                .unwrap_or_else(|e| panic!("{q}: {e}"));
        }
        assert_eq!(d.count("pages"), 1);
        assert!(d.search_page_text("  ", 5).unwrap().is_empty());
        assert!(d.search_page_text("...", 5).unwrap().is_empty());
    }

    #[test]
    fn search_matches_all_words_as_prefixes_and_ranks_title_hits() {
        let mut d = db_with(&["https://a.test/", "https://b.test/"]);
        d.record_page_text(
            "https://a.test/",
            "Gardening",
            "tomato plants need sun and water",
            1,
            false,
        )
        .unwrap();
        d.record_page_text(
            "https://b.test/",
            "Tomato guide",
            "all about growing",
            2,
            false,
        )
        .unwrap();
        let hits = d.search_page_text("tomat", 5).unwrap();
        assert_eq!(hits[0].url, "https://b.test/", "title hit first");
        assert_eq!(hits.len(), 2);
        let hits = d.search_page_text("tomato sun", 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].url, "https://a.test/");
    }

    #[test]
    fn diacritics_fold() {
        let mut d = db_with(&["https://a.test/"]);
        d.record_page_text("https://a.test/", "Café", "crème brûlée", 1, false)
            .unwrap();
        assert_eq!(d.search_page_text("creme brulee", 5).unwrap().len(), 1);
        assert_eq!(d.search_page_text("CAFE", 5).unwrap().len(), 1);
    }

    #[test]
    fn private_or_unknown_or_non_web_page_text_writes_nothing() {
        let mut d = db_with(&["https://a.test/"]);
        assert!(
            !d.record_page_text("https://a.test/", "t", "body", 1, true)
                .unwrap()
        );
        assert!(
            !d.record_page_text("https://unvisited.test/", "t", "body", 1, false)
                .unwrap()
        );
        assert!(
            !d.record_page_text("file:///x", "t", "body", 1, false)
                .unwrap()
        );
        assert_eq!(d.count("pages"), 0);
    }

    #[test]
    fn deleting_history_row_removes_its_page_text() {
        let mut d = db_with(&["https://a.test/", "https://b.test/"]);
        d.record_page_text("https://a.test/", "t", "alpha", 1, false)
            .unwrap();
        d.record_page_text("https://b.test/", "t", "beta", 1, false)
            .unwrap();
        d.delete_url("https://a.test/").unwrap();
        assert!(d.search_page_text("alpha", 5).unwrap().is_empty());
        assert_eq!(d.search_page_text("beta", 5).unwrap().len(), 1);
    }

    #[test]
    fn prune_and_clear_range_remove_orphaned_text() {
        let mut d = HistoryDb::open_in_memory("p").unwrap();
        let day = 86_400;
        let now = 1_000 * day;
        d.record_visit(
            &Visit {
                url: "https://old.test/",
                title: "o",
                at: now - 200 * day,
            },
            false,
        )
        .unwrap();
        d.record_visit(
            &Visit {
                url: "https://mid.test/",
                title: "m",
                at: now - 10 * day,
            },
            false,
        )
        .unwrap();
        d.record_visit(
            &Visit {
                url: "https://new.test/",
                title: "n",
                at: now,
            },
            false,
        )
        .unwrap();
        for u in ["old", "mid", "new"] {
            d.record_page_text(&format!("https://{u}.test/"), u, "shared words", 1, false)
                .unwrap();
        }
        d.prune(RETENTION_DAYS, now).unwrap();
        assert_eq!(d.count("pages"), 2);
        d.clear_range(now - 20 * day, now - 5 * day).unwrap();
        let left = d.search_page_text("shared", 5).unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].url, "https://new.test/");
    }

    #[test]
    fn fts_index_integrity_check_passes_after_churn() {
        let mut d = db_with(&["https://a.test/", "https://b.test/"]);
        for i in 0..20 {
            d.record_page_text(
                "https://a.test/",
                "t",
                &format!("body number {i}"),
                i,
                false,
            )
            .unwrap();
            d.record_page_text("https://b.test/", "t", "other", i, false)
                .unwrap();
        }
        d.delete_url("https://b.test/").unwrap();
        d.conn
            .execute(
                "INSERT INTO page_fts(page_fts, rank) VALUES('integrity-check', 1)",
                [],
            )
            .unwrap();
    }

    #[test]
    fn page_text_is_per_profile() {
        let dir = crate::db::tests::tempdir();
        let p = dir.join("h.db");
        let mut a = HistoryDb::open(&p, "a").unwrap();
        let mut b = HistoryDb::open(&p, "b").unwrap();
        a.record_visit(
            &Visit {
                url: "https://s.test/",
                title: "t",
                at: 1,
            },
            false,
        )
        .unwrap();
        a.record_page_text("https://s.test/", "t", "secret words", 1, false)
            .unwrap();
        assert!(b.search_page_text("secret", 5).unwrap().is_empty());
        let _ = &mut b;
    }
}
