//! SQLite history store. One connection per profile; every write takes `private` and returns
//! early when it is set, so a private tab never reaches the file.

use crate::{Error, Result};
use rusqlite::{Connection, params};
use std::path::Path;

pub const RETENTION_DAYS: i64 = 100;
pub const SCHEMA_VERSION: i32 = 1;
/// Nook scans at most this many of the newest rows per history query.
const SEARCH_SCAN: i64 = 5000;
const DAY: i64 = 86_400;

pub struct Visit<'a> {
    pub url: &'a str,
    pub title: &'a str,
    /// Unix seconds.
    pub at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryRow {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub visit_count: u32,
    pub first_visit: i64,
    pub last_visit: i64,
}

pub struct HistoryDb {
    pub(crate) conn: Connection,
    pub(crate) profile: String,
}

impl HistoryDb {
    pub fn open(path: &Path, profile: &str) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        Self::init(Connection::open(path)?, profile)
    }

    pub fn open_in_memory(profile: &str) -> Result<Self> {
        Self::init(Connection::open_in_memory()?, profile)
    }

    fn init(conn: Connection, profile: &str) -> Result<Self> {
        // Memory caps from technical-plan §3.
        conn.execute_batch(
            "PRAGMA cache_size=-2000; PRAGMA mmap_size=0; PRAGMA secure_delete=ON;",
        )?;
        // Ignore the returned mode: in-memory databases answer "memory".
        let _ = conn.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()));
        let found: i32 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if found > SCHEMA_VERSION {
            return Err(Error::SchemaTooNew {
                found,
                supported: SCHEMA_VERSION,
            });
        }
        if found < 1 {
            migrate_to_v1(&conn)?;
        }
        Ok(Self {
            conn,
            profile: profile.to_string(),
        })
    }

    pub fn profile(&self) -> &str {
        &self.profile
    }

    /// Returns `Ok(false)` without touching the DB when `private`, or for non-web URLs.
    pub fn record_visit(&mut self, v: &Visit, private: bool) -> Result<bool> {
        Ok(self.import_visits(std::slice::from_ref(v), private)? == 1)
    }

    /// Returns how many visits were stored.
    pub fn import_visits(&mut self, vs: &[Visit], private: bool) -> Result<usize> {
        if private {
            return Ok(0);
        }
        let tx = self.conn.transaction()?;
        let mut stored = 0;
        {
            let mut up = tx.prepare_cached(
                "INSERT INTO history(profile,url,title,visit_count,first_visit,last_visit) VALUES(?1,?2,?3,1,?4,?4)
                 ON CONFLICT(profile,url) DO UPDATE SET
                   visit_count = visit_count + 1,
                   first_visit = MIN(first_visit, excluded.first_visit),
                   title = CASE WHEN excluded.last_visit >= last_visit AND excluded.title <> '' THEN excluded.title ELSE title END,
                   last_visit = MAX(last_visit, excluded.last_visit)",
            )?;
            for v in vs {
                let Ok(u) = url::Url::parse(v.url) else {
                    continue;
                };
                if !matches!(u.scheme(), "http" | "https") {
                    continue;
                }
                let title = if v.title.is_empty() {
                    u.host_str().unwrap_or("Unknown")
                } else {
                    v.title
                };
                up.execute(params![self.profile, v.url, title, v.at])?;
                stored += 1;
            }
        }
        tx.commit()?;
        Ok(stored)
    }

    pub fn recent(&self, limit: usize, offset: usize) -> Result<Vec<HistoryRow>> {
        let mut st = self.conn.prepare_cached(
            "SELECT id,url,title,visit_count,first_visit,last_visit FROM history
             WHERE profile=?1 ORDER BY last_visit DESC, id DESC LIMIT ?2 OFFSET ?3",
        )?;
        let rows = st.query_map(params![self.profile, limit as i64, offset as i64], row)?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Nook's rule: the newest 5000 rows, every word a case-insensitive substring of title or URL.
    pub fn search_history(&self, query: &str, limit: usize) -> Result<Vec<HistoryRow>> {
        let words: Vec<String> = query.split_whitespace().map(like_escape).collect();
        if words.is_empty() {
            return self.recent(limit, 0);
        }
        let mut sql = String::from(
            "SELECT id,url,title,visit_count,first_visit,last_visit FROM
             (SELECT * FROM history WHERE profile=?1 ORDER BY last_visit DESC, id DESC LIMIT ?2) WHERE 1",
        );
        for i in 0..words.len() {
            let p = i + 4;
            sql.push_str(&format!(
                " AND (title LIKE ?{p} ESCAPE '\\' OR url LIKE ?{p} ESCAPE '\\')"
            ));
        }
        sql.push_str(" ORDER BY last_visit DESC, id DESC LIMIT ?3");
        let mut st = self.conn.prepare_cached(&sql)?;
        let mut args: Vec<Box<dyn rusqlite::ToSql>> = vec![
            Box::new(self.profile.clone()),
            Box::new(SEARCH_SCAN),
            Box::new(limit as i64),
        ];
        args.extend(
            words
                .into_iter()
                .map(|w| Box::new(format!("%{w}%")) as Box<dyn rusqlite::ToSql>),
        );
        let rows = st.query_map(
            rusqlite::params_from_iter(args.iter().map(|a| a.as_ref())),
            row,
        )?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    pub fn delete_url(&mut self, url: &str) -> Result<()> {
        self.conn.execute(
            "DELETE FROM history WHERE profile=?1 AND url=?2",
            params![self.profile, url],
        )?;
        self.drop_orphans()
    }

    /// Deletes rows last visited more than `older_than_days` before `now`. Returns rows removed.
    pub fn prune(&mut self, older_than_days: i64, now: i64) -> Result<usize> {
        let cutoff = now - older_than_days * DAY;
        let n = self.conn.execute(
            "DELETE FROM history WHERE profile=?1 AND last_visit < ?2",
            params![self.profile, cutoff],
        )?;
        self.conn.execute(
            "DELETE FROM learner WHERE profile=?1 AND updated < ?2",
            params![self.profile, cutoff],
        )?;
        self.drop_orphans()?;
        Ok(n)
    }

    /// Deletes rows last visited in `[from, to)`. Returns rows removed.
    pub fn clear_range(&mut self, from: i64, to: i64) -> Result<usize> {
        let n = self.conn.execute(
            "DELETE FROM history WHERE profile=?1 AND last_visit >= ?2 AND last_visit < ?3",
            params![self.profile, from, to],
        )?;
        self.drop_orphans()?;
        Ok(n)
    }

    /// Page text never outlives its history row.
    fn drop_orphans(&mut self) -> Result<()> {
        self.conn.execute(
            "DELETE FROM pages WHERE profile=?1 AND url NOT IN (SELECT url FROM history WHERE profile=?1)",
            params![self.profile],
        )?;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn count(&self, table: &str) -> i64 {
        self.conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }
}

fn row(r: &rusqlite::Row) -> rusqlite::Result<HistoryRow> {
    Ok(HistoryRow {
        id: r.get(0)?,
        url: r.get(1)?,
        title: r.get(2)?,
        visit_count: r.get(3)?,
        first_visit: r.get(4)?,
        last_visit: r.get(5)?,
    })
}

fn like_escape(w: &str) -> String {
    w.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn migrate_to_v1(conn: &Connection) -> Result<()> {
    // v0 had no schema we shipped; a pre-release `history` without `profile` is dropped and rebuilt.
    conn.execute_batch(
        "BEGIN;
         DROP TABLE IF EXISTS history;
         CREATE TABLE history(
           id INTEGER PRIMARY KEY, profile TEXT NOT NULL, url TEXT NOT NULL, title TEXT NOT NULL DEFAULT '',
           visit_count INTEGER NOT NULL DEFAULT 1, first_visit INTEGER NOT NULL, last_visit INTEGER NOT NULL,
           UNIQUE(profile,url));
         CREATE INDEX history_last ON history(profile,last_visit);
         CREATE INDEX history_visits ON history(profile,visit_count DESC);
         CREATE TABLE IF NOT EXISTS pages(
           id INTEGER PRIMARY KEY, profile TEXT NOT NULL, url TEXT NOT NULL, title TEXT NOT NULL DEFAULT '',
           body TEXT NOT NULL DEFAULT '', visited_at INTEGER NOT NULL, UNIQUE(profile,url));
         CREATE VIRTUAL TABLE IF NOT EXISTS page_fts USING fts5(title, body, content='pages', content_rowid='id',
           tokenize='unicode61 remove_diacritics 2');
         CREATE TRIGGER IF NOT EXISTS pages_ai AFTER INSERT ON pages BEGIN
           INSERT INTO page_fts(rowid,title,body) VALUES(new.id,new.title,new.body); END;
         CREATE TRIGGER IF NOT EXISTS pages_ad AFTER DELETE ON pages BEGIN
           INSERT INTO page_fts(page_fts,rowid,title,body) VALUES('delete',old.id,old.title,old.body); END;
         CREATE TRIGGER IF NOT EXISTS pages_au AFTER UPDATE ON pages BEGIN
           INSERT INTO page_fts(page_fts,rowid,title,body) VALUES('delete',old.id,old.title,old.body);
           INSERT INTO page_fts(rowid,title,body) VALUES(new.id,new.title,new.body); END;
         CREATE TABLE IF NOT EXISTS learner(
           profile TEXT NOT NULL, query TEXT NOT NULL, result TEXT NOT NULL, score REAL NOT NULL, updated INTEGER NOT NULL,
           PRIMARY KEY(profile,query,result));
         PRAGMA user_version=1;
         COMMIT;",
    )?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use rusqlite::OptionalExtension;

    fn db() -> HistoryDb {
        HistoryDb::open_in_memory("p1").unwrap()
    }
    fn v<'a>(url: &'a str, title: &'a str, at: i64) -> Visit<'a> {
        Visit { url, title, at }
    }

    #[test]
    fn pragmas_set() {
        let d = db();
        let get = |p: &str| {
            d.conn
                .query_row(&format!("PRAGMA {p}"), [], |r| r.get::<_, i64>(0))
                .optional()
                .unwrap()
        };
        assert_eq!(get("cache_size"), Some(-2000));
        // Some SQLite builds return no row at all when mmap is compiled out; that is also "off".
        assert!(matches!(get("mmap_size"), None | Some(0)));
        assert_eq!(get("user_version"), Some(1));
    }

    #[test]
    fn newer_user_version_refuses_to_open() {
        let dir = tempdir();
        let p = dir.join("h.db");
        Connection::open(&p)
            .unwrap()
            .execute_batch("PRAGMA user_version=99")
            .unwrap();
        assert!(matches!(
            HistoryDb::open(&p, "p"),
            Err(Error::SchemaTooNew { found: 99, .. })
        ));
    }

    #[test]
    fn v0_db_migrates_to_v1() {
        let dir = tempdir();
        let p = dir.join("h.db");
        Connection::open(&p)
            .unwrap()
            .execute_batch("CREATE TABLE history(url TEXT); INSERT INTO history VALUES('x')")
            .unwrap();
        let mut d = HistoryDb::open(&p, "p").unwrap();
        assert!(
            d.record_visit(&v("https://a.test/", "A", 10), false)
                .unwrap()
        );
        assert_eq!(d.count("history"), 1);
    }

    #[test]
    fn private_visit_writes_nothing() {
        let mut d = db();
        assert!(!d.record_visit(&v("https://a.test/", "A", 1), true).unwrap());
        assert_eq!(
            d.import_visits(&[v("https://a.test/", "A", 1)], true)
                .unwrap(),
            0
        );
        assert_eq!(d.count("history"), 0);
    }

    #[test]
    fn repeat_visit_increments_and_older_import_does_not_move_last_visit() {
        let mut d = db();
        d.record_visit(&v("https://a.test/", "New", 100), false)
            .unwrap();
        d.record_visit(&v("https://a.test/", "Old", 50), false)
            .unwrap();
        let r = &d.recent(10, 0).unwrap()[0];
        assert_eq!((r.visit_count, r.first_visit, r.last_visit), (2, 50, 100));
        assert_eq!(r.title, "New");
    }

    #[test]
    fn non_http_urls_ignored() {
        let mut d = db();
        assert!(
            !d.record_visit(&v("file:///etc/passwd", "x", 1), false)
                .unwrap()
        );
        assert!(!d.record_visit(&v("about:blank", "x", 1), false).unwrap());
        assert!(!d.record_visit(&v("not a url", "x", 1), false).unwrap());
        assert_eq!(d.count("history"), 0);
    }

    #[test]
    fn empty_title_falls_back_to_host() {
        let mut d = db();
        d.record_visit(&v("https://a.test/x", "", 1), false)
            .unwrap();
        assert_eq!(d.recent(1, 0).unwrap()[0].title, "a.test");
    }

    #[test]
    fn profiles_are_isolated() {
        let dir = tempdir();
        let p = dir.join("h.db");
        let mut a = HistoryDb::open(&p, "a").unwrap();
        let mut b = HistoryDb::open(&p, "b").unwrap();
        a.record_visit(&v("https://s.test/", "S", 1), false)
            .unwrap();
        a.record_visit(&v("https://s.test/", "S", 2), false)
            .unwrap();
        b.record_visit(&v("https://s.test/", "S", 3), false)
            .unwrap();
        assert_eq!(a.recent(5, 0).unwrap()[0].visit_count, 2);
        assert_eq!(b.recent(5, 0).unwrap()[0].visit_count, 1);
    }

    #[test]
    fn search_requires_every_word_and_is_newest_first() {
        let mut d = db();
        d.record_visit(&v("https://a.test/rust", "Rust book", 1), false)
            .unwrap();
        d.record_visit(&v("https://b.test/go", "Go and Rust", 2), false)
            .unwrap();
        d.record_visit(&v("https://c.test/go", "Go only", 3), false)
            .unwrap();
        let hits = d.search_history("RUST go", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].url, "https://b.test/go");
        let hits = d.search_history("rust", 10).unwrap();
        assert_eq!(
            hits.iter().map(|h| h.last_visit).collect::<Vec<_>>(),
            [2, 1]
        );
    }

    #[test]
    fn search_escapes_like_wildcards() {
        let mut d = db();
        d.record_visit(&v("https://a.test/", "100% done", 1), false)
            .unwrap();
        d.record_visit(&v("https://b.test/", "1000 done", 2), false)
            .unwrap();
        d.record_visit(&v("https://c.test/", "snake_case", 3), false)
            .unwrap();
        d.record_visit(&v("https://d.test/", "snakeXcase", 4), false)
            .unwrap();
        assert_eq!(d.search_history("100%", 10).unwrap().len(), 1);
        assert_eq!(d.search_history("snake_case", 10).unwrap().len(), 1);
    }

    #[test]
    fn prune_drops_rows_older_than_cutoff() {
        let mut d = db();
        let now = 1_000 * DAY;
        d.record_visit(&v("https://old.test/", "o", now - 101 * DAY), false)
            .unwrap();
        d.record_visit(&v("https://new.test/", "n", now - 99 * DAY), false)
            .unwrap();
        assert_eq!(d.prune(RETENTION_DAYS, now).unwrap(), 1);
        assert_eq!(d.recent(10, 0).unwrap()[0].url, "https://new.test/");
    }

    #[test]
    fn clear_range_is_half_open() {
        let mut d = db();
        for (i, u) in ["https://a.test/", "https://b.test/", "https://c.test/"]
            .iter()
            .enumerate()
        {
            d.record_visit(&v(u, "t", 10 + i as i64), false).unwrap();
        }
        assert_eq!(d.clear_range(10, 12).unwrap(), 2);
        assert_eq!(d.recent(10, 0).unwrap().len(), 1);
    }

    pub(crate) fn tempdir() -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let p = std::env::temp_dir().join(format!(
            "onyx-history-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&p).unwrap();
        p
    }
}
