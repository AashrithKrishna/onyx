//! What the user read: passages that stayed on screen long enough to read, searchable by what
//! the user remembers about them ("that pfas enzyme article on github last month").
//!
//! Passages live next to page text in the history database. They need a history row, never come
//! back without one, and go when it goes (`drop_orphans`). The tables are created with
//! `IF NOT EXISTS` on every open instead of a `user_version` bump, so an older build can still
//! open the file.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, params};

use crate::page_text::PageMatch;
use crate::{HistoryDb, Result};

/// Shortest passage worth keeping, in characters.
pub const PASSAGE_MIN_CHARS: usize = 40;
/// Longest passage kept, in characters (cut on a char boundary).
pub const PASSAGE_MAX_CHARS: usize = 2000;
/// Longest heading kept, in characters.
pub const HEADING_MAX_CHARS: usize = 200;
/// Passage text kept per page, in bytes. New passages past it are dropped; known ones still update.
pub const PAGE_PASSAGE_CAP: usize = 100 * 1024;
/// Passages taken from one call; the page script sends at most this many at a time.
pub const PASSAGES_PER_CALL: usize = 40;
/// Distinct pages of one site that may get passages in a day; more is a page script lying or a
/// crawler-like site, and what is read there stops being kept.
pub const SITE_URLS_PER_DAY: i64 = 200;
/// Passage text kept in all, in bytes; the least recently read go first.
pub const PASSAGES_MAX_BYTES: i64 = 50 * 1024 * 1024;
/// Candidate rows read per search before grouping by page.
const CANDIDATES: i64 = 200;
const DAY: i64 = 86_400;

/// One passage the user read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Passage {
    pub text: String,
    /// The nearest heading above it, if the page had one.
    pub heading: Option<String>,
    /// How long it was on screen while the user was there, in milliseconds.
    pub dwell_ms: u32,
}

/// A search, already understood. Build one with [`parse_query`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemoryQuery {
    /// Each must appear (as a word prefix) in the passage, its heading, the page title or host.
    pub words: Vec<String>,
    /// Exact phrases ("…" in the query).
    pub phrases: Vec<String>,
    /// A host or host label, from `site:x`, `on x.y` or `from x.y`.
    pub site: Option<String>,
    /// Read at or after (Unix seconds).
    pub from: Option<i64>,
    /// Read before (Unix seconds).
    pub to: Option<i64>,
}

impl MemoryQuery {
    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
            && self.phrases.is_empty()
            && self.site.is_none()
            && self.from.is_none()
            && self.to.is_none()
    }

    fn has_text(&self) -> bool {
        !self.words.is_empty() || !self.phrases.is_empty()
    }
}

/// One page found, with the passage that matched best.
#[derive(Clone, Debug, PartialEq)]
pub struct MemoryHit {
    pub url: String,
    pub title: String,
    /// The passage's heading, or empty.
    pub heading: String,
    /// A short piece of the passage around the match.
    pub snippet: String,
    /// The whole passage, for [`jump_url`]; `None` for a page known only by its page text.
    pub passage: Option<String>,
    /// When it was last read (Unix seconds).
    pub read_at: i64,
    pub dwell_ms: u32,
    pub score: f64,
}

impl MemoryHit {
    /// The address to open: the page scrolled to the passage when there is one.
    pub fn open_url(&self) -> String {
        match &self.passage {
            Some(p) => jump_url(&self.url, p),
            None => self.url.clone(),
        }
    }
}

// MARK: - Schema

pub(crate) fn ensure_tables(conn: &Connection) -> Result<()> {
    let existed: bool = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='passage_fts'",
            [],
            |_| Ok(()),
        )
        .optional()?
        .is_some();
    if existed {
        return Ok(());
    }
    conn.execute_batch(
        "BEGIN IMMEDIATE;
         CREATE TABLE IF NOT EXISTS passages(
           id INTEGER PRIMARY KEY, profile TEXT NOT NULL, url TEXT NOT NULL,
           title TEXT NOT NULL DEFAULT '', heading TEXT NOT NULL DEFAULT '', body TEXT NOT NULL,
           site TEXT NOT NULL DEFAULT '', hash INTEGER NOT NULL,
           first_read INTEGER NOT NULL, last_read INTEGER NOT NULL, dwell_ms INTEGER NOT NULL DEFAULT 0,
           UNIQUE(profile,url,hash));
         CREATE INDEX IF NOT EXISTS passages_last ON passages(profile,last_read);
         CREATE VIRTUAL TABLE IF NOT EXISTS passage_fts USING fts5(title, heading, body, site,
           content='passages', content_rowid='id', tokenize='unicode61 remove_diacritics 2');
         INSERT INTO passage_fts(passage_fts, rank) VALUES('secure-delete', 1);
         CREATE TRIGGER IF NOT EXISTS passages_ai AFTER INSERT ON passages BEGIN
           INSERT INTO passage_fts(rowid,title,heading,body,site)
             VALUES(new.id,new.title,new.heading,new.body,new.site); END;
         CREATE TRIGGER IF NOT EXISTS passages_ad AFTER DELETE ON passages BEGIN
           INSERT INTO passage_fts(passage_fts,rowid,title,heading,body,site)
             VALUES('delete',old.id,old.title,old.heading,old.body,old.site); END;
         CREATE TRIGGER IF NOT EXISTS passages_au AFTER UPDATE OF title,heading,body,site ON passages
           WHEN old.title IS NOT new.title OR old.heading IS NOT new.heading OR old.body IS NOT new.body OR old.site IS NOT new.site BEGIN
           INSERT INTO passage_fts(passage_fts,rowid,title,heading,body,site)
             VALUES('delete',old.id,old.title,old.heading,old.body,old.site);
           INSERT INTO passage_fts(rowid,title,heading,body,site)
             VALUES(new.id,new.title,new.heading,new.body,new.site); END;
         COMMIT;",
    )?;
    Ok(())
}

/// Deletes at most `limit` passages whose page is no longer in the history, and returns how many.
/// Wiping a passage's words from the index takes milliseconds, so large amounts go in batches;
/// meanwhile no search finds them. When none would be left, all of them go at once.
pub(crate) fn drop_orphan_passages(
    conn: &Connection,
    profile: &str,
    limit: usize,
) -> Result<usize> {
    let kept: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM passages p WHERE p.profile<>?1
           OR EXISTS(SELECT 1 FROM history h WHERE h.profile=p.profile AND h.url=p.url))",
        params![profile],
        |r| r.get(0),
    )?;
    if !kept {
        return wipe_passages(conn);
    }
    Ok(conn.execute(
        "DELETE FROM passages WHERE id IN (SELECT p.id FROM passages p WHERE p.profile=?1
           AND NOT EXISTS(SELECT 1 FROM history h WHERE h.profile=p.profile AND h.url=p.url) LIMIT ?2)",
        params![profile, limit as i64],
    )?)
}

/// Deletes every passage and its index in one go, without the per-row trigger. Run it inside a
/// transaction.
fn wipe_passages(conn: &Connection) -> Result<usize> {
    let n = conn.query_row("SELECT COUNT(*) FROM passages", [], |r| r.get::<_, i64>(0))?;
    if n > 0 {
        conn.execute_batch(
            "DROP TRIGGER IF EXISTS passages_ad;
             DELETE FROM passages;
             INSERT INTO passage_fts(passage_fts) VALUES('delete-all');
             CREATE TRIGGER passages_ad AFTER DELETE ON passages BEGIN
               INSERT INTO passage_fts(passage_fts,rowid,title,heading,body,site)
                 VALUES('delete',old.id,old.title,old.heading,old.body,old.site); END;",
        )?;
    }
    Ok(n as usize)
}

/// Deletes the least recently read passages until what is kept fits in `max_bytes`.
pub(crate) fn prune_passages(tx: &Connection, profile: &str, max_bytes: i64) -> Result<()> {
    let total: i64 = tx.query_row(
        "SELECT COALESCE(SUM(length(CAST(body AS BLOB))),0) FROM passages WHERE profile=?1",
        params![profile],
        |r| r.get(0),
    )?;
    if total <= max_bytes {
        return Ok(());
    }
    let mut over = total - max_bytes;
    let mut st = tx.prepare(
        "SELECT id, length(CAST(body AS BLOB)) FROM passages WHERE profile=?1 ORDER BY last_read, id",
    )?;
    let mut ids = Vec::new();
    let mut rows = st.query(params![profile])?;
    while over > 0 {
        let Some(r) = rows.next()? else { break };
        ids.push(r.get::<_, i64>(0)?);
        over -= r.get::<_, i64>(1)?;
    }
    drop(rows);
    drop(st);
    for id in ids {
        tx.execute("DELETE FROM passages WHERE id=?1", params![id])?;
    }
    Ok(())
}

// MARK: - Text helpers

/// Collapses runs of whitespace (and drops control characters) and trims.
fn tidy(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for w in s.split(|c: char| c.is_whitespace() || c.is_control()) {
        if w.is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    out
}

fn cut_chars(s: &str, max: usize) -> &str {
    match s.char_indices().nth(max) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

/// FNV-1a over the lowercased text: the same passage read twice is one row.
fn text_hash(s: &str) -> i64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.to_lowercase().bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h as i64
}

/// Lowercase host without `www.`.
fn host_of(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_lowercase))
        .map(|h| h.strip_prefix("www.").map(str::to_owned).unwrap_or(h))
        .unwrap_or_default()
}

/// `site` is a host ("github.com") or one of its labels ("github").
pub fn site_matches(host: &str, site: &str) -> bool {
    let site = site.trim_start_matches("www.");
    if site.is_empty() {
        return true;
    }
    host == site
        || host.ends_with(&format!(".{site}"))
        || host.starts_with(&format!("{site}."))
        || host.contains(&format!(".{site}."))
}

/// The query's site as SQL narrows by it before its row limit, or empty. `site_matches` decides.
fn site_filter(q: &MemoryQuery) -> &str {
    q.site
        .as_deref()
        .map_or("", |s| s.trim_start_matches("www."))
}

fn quoted(term: &str) -> String {
    format!("\"{}\"", term.replace('"', "\"\""))
}

/// Every word as a quoted prefix term and every phrase as a quoted phrase, joined by `joiner`
/// (`" "` for all required, `" OR "` for any). No FTS5 operator in the query reaches the parser.
fn match_expression(q: &MemoryQuery, joiner: &str) -> Option<String> {
    let mut terms: Vec<String> = q
        .words
        .iter()
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .map(|w| format!("{}*", quoted(w)))
        .collect();
    terms.extend(
        q.phrases
            .iter()
            .filter(|p| p.chars().any(char::is_alphanumeric))
            .map(|p| quoted(p)),
    );
    (!terms.is_empty()).then(|| terms.join(joiner))
}

// MARK: - Recording

// Searches say CROSS JOIN so SQLite starts from the word index. Left to choose, it can start from
// the table and search the index again for every row: minutes once a lot is kept.

impl HistoryDb {
    /// Stores passages the user read on a page that has a history row. A passage read again keeps
    /// the longer dwell and moves `last_read` forward. Returns how many passages it stored or
    /// updated; `0` when private, not http(s), or not in history. Short passages are skipped,
    /// long ones cut, and at most `PAGE_PASSAGE_CAP` bytes are kept per page.
    pub fn record_passages(
        &mut self,
        url: &str,
        title: &str,
        passages: &[Passage],
        at: i64,
        private: bool,
    ) -> Result<usize> {
        let web = url::Url::parse(url).is_ok_and(|u| {
            matches!(u.scheme(), "http" | "https")
                && u.host_str().is_some_and(crate::url_utils::is_public_host)
        });
        if private || !web || passages.is_empty() {
            return Ok(0);
        }
        let tx = self.conn.transaction()?;
        let in_history: bool = tx
            .query_row(
                "SELECT 1 FROM history WHERE profile=?1 AND url=?2",
                params![self.profile, url],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if !in_history {
            return Ok(0);
        }
        let mut used: i64 = tx.query_row(
            "SELECT COALESCE(SUM(length(CAST(body AS BLOB))),0) FROM passages WHERE profile=?1 AND url=?2",
            params![self.profile, url],
            |r| r.get(0),
        )?;
        let site = host_of(url);
        if used == 0 {
            let urls: i64 = tx.query_row(
                "SELECT COUNT(DISTINCT url) FROM passages WHERE profile=?1 AND site=?2 AND last_read >= ?3",
                params![self.profile, site, at - DAY],
                |r| r.get(0),
            )?;
            if urls >= SITE_URLS_PER_DAY {
                return Ok(0);
            }
        }
        let title = cut_chars(&tidy(title), HEADING_MAX_CHARS).to_owned();
        let mut stored = 0;
        // Adding up everything kept is slow once it is large, so it happens once in 64 passages.
        let mut prune = false;
        {
            let mut bump = tx.prepare_cached(
                "UPDATE passages SET dwell_ms = MAX(dwell_ms, ?4), last_read = MAX(last_read, ?5),
                   title = CASE WHEN ?6 <> '' THEN ?6 ELSE title END
                 WHERE profile=?1 AND url=?2 AND hash=?3",
            )?;
            let mut add = tx.prepare_cached(
                "INSERT INTO passages(profile,url,title,heading,body,site,hash,first_read,last_read,dwell_ms)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?8,?9)",
            )?;
            for p in passages.iter().take(PASSAGES_PER_CALL) {
                let text = tidy(&p.text);
                if text.chars().count() < PASSAGE_MIN_CHARS {
                    continue;
                }
                let text = cut_chars(&text, PASSAGE_MAX_CHARS);
                let hash = text_hash(text);
                if bump.execute(params![self.profile, url, hash, p.dwell_ms, at, title])? > 0 {
                    stored += 1;
                    continue;
                }
                if used + text.len() as i64 > PAGE_PASSAGE_CAP as i64 {
                    continue;
                }
                let heading = p.heading.as_deref().map(tidy).unwrap_or_default();
                let heading = cut_chars(&heading, HEADING_MAX_CHARS);
                add.execute(params![
                    self.profile,
                    url,
                    title,
                    heading,
                    text,
                    site,
                    hash,
                    at,
                    p.dwell_ms
                ])?;
                used += text.len() as i64;
                stored += 1;
                prune |= hash % 64 == 0;
            }
        }
        if prune {
            prune_passages(&tx, &self.profile, PASSAGES_MAX_BYTES)?;
        }
        tx.commit()?;
        Ok(stored)
    }

    /// Forgets every passage that was read (history rows and page text stay). Returns how many.
    pub fn clear_passages(&mut self) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let others: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM passages WHERE profile<>?1)",
            params![self.profile],
            |r| r.get(0),
        )?;
        let n = if others {
            tx.execute(
                "DELETE FROM passages WHERE profile=?1",
                params![self.profile],
            )?
        } else {
            wipe_passages(&tx)?
        };
        tx.commit()?;
        self.scrub_log();
        Ok(n)
    }

    /// Whether `url` has a history row in this profile.
    pub fn has_url(&self, url: &str) -> Result<bool> {
        Ok(self
            .conn
            .query_row(
                "SELECT 1 FROM history WHERE profile=?1 AND url=?2",
                params![self.profile, url],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    }

    // MARK: - Searching

    /// Pages the user read that fit the query, best first, one per page with its best passage.
    /// Pages known only by their page text come back too, after passage hits of equal score.
    /// A query with filters but no words lists what was read in that range, newest first.
    pub fn search_memory(&self, q: &MemoryQuery, now: i64, limit: usize) -> Result<Vec<MemoryHit>> {
        if q.is_empty() || limit == 0 {
            return Ok(vec![]);
        }
        let from = q.from.unwrap_or(i64::MIN);
        let to = q.to.unwrap_or(i64::MAX);
        let mut hits: Vec<MemoryHit> = if q.has_text() {
            let all = match_expression(q, " ").unwrap_or_default();
            let mut h = self.passage_hits(&all, q, from, to, now)?;
            h.extend(self.page_hits(&all, q, from, to, now)?);
            if h.is_empty() && q.words.len() + q.phrases.len() > 1 {
                let any = match_expression(q, " OR ").unwrap_or_default();
                h = self.passage_hits(&any, q, from, to, now)?;
                h.extend(self.page_hits(&any, q, from, to, now)?);
            }
            h
        } else {
            self.recent_passages(q, from, to)?
        };
        // One hit per page: its best passage; a page-text hit only when no passage matched.
        let mut best: HashMap<String, MemoryHit> = HashMap::new();
        for h in hits.drain(..) {
            match best.get(&h.url) {
                Some(b) if !better(&h, b) => {}
                _ => {
                    best.insert(h.url.clone(), h);
                }
            }
        }
        let mut out: Vec<MemoryHit> = best.into_values().collect();
        out.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then(b.read_at.cmp(&a.read_at))
                .then(a.url.cmp(&b.url))
        });
        out.truncate(limit);
        Ok(out)
    }

    fn passage_hits(
        &self,
        expr: &str,
        q: &MemoryQuery,
        from: i64,
        to: i64,
        now: i64,
    ) -> Result<Vec<MemoryHit>> {
        let mut st = self.conn.prepare_cached(
            "SELECT p.url, p.title, p.heading, p.body, snippet(passage_fts,2,'','','…',16),
                    p.last_read, p.dwell_ms, bm25(passage_fts, 3.0, 2.0, 1.0, 2.0), p.site
             FROM passage_fts CROSS JOIN passages p ON p.id = passage_fts.rowid
             WHERE passage_fts MATCH ?1 AND p.profile = ?2 AND p.last_read >= ?3 AND p.last_read < ?4
               AND EXISTS(SELECT 1 FROM history h WHERE h.profile = p.profile AND h.url = p.url)
               AND (?6 = '' OR instr('.' || p.site || '.', '.' || ?6 || '.') > 0)
             ORDER BY bm25(passage_fts, 3.0, 2.0, 1.0, 2.0) LIMIT ?5",
        )?;
        let site = site_filter(q);
        let rows = st.query_map(
            params![expr, self.profile, from, to, CANDIDATES, site],
            |r| {
                let bm25: f64 = r.get(7)?;
                let read_at: i64 = r.get(5)?;
                let dwell_ms: u32 = r.get(6)?;
                let site: String = r.get(8)?;
                Ok((
                    site,
                    MemoryHit {
                        url: r.get(0)?,
                        title: r.get(1)?,
                        heading: r.get(2)?,
                        passage: Some(r.get(3)?),
                        snippet: r.get(4)?,
                        read_at,
                        dwell_ms,
                        score: score(-bm25, dwell_ms, read_at, now),
                    },
                ))
            },
        )?;
        let mut out = vec![];
        for r in rows {
            let (site, hit) = r?;
            if q.site.as_deref().is_none_or(|s| site_matches(&site, s)) {
                out.push(hit);
            }
        }
        Ok(out)
    }

    /// Page text (step 6's snapshot) for pages, so a page read before passages existed, or read
    /// too quickly to count, can still be found.
    fn page_hits(
        &self,
        expr: &str,
        q: &MemoryQuery,
        from: i64,
        to: i64,
        now: i64,
    ) -> Result<Vec<MemoryHit>> {
        let mut st = self.conn.prepare_cached(
            "SELECT p.url, p.title, snippet(page_fts,-1,'','','…',16), p.visited_at,
                    bm25(page_fts, 5.0, 1.0)
             FROM page_fts CROSS JOIN pages p ON p.id = page_fts.rowid
             WHERE page_fts MATCH ?1 AND p.profile = ?2 AND p.visited_at >= ?3 AND p.visited_at < ?4
               AND (?6 = '' OR instr(lower(p.url), ?6) > 0)
             ORDER BY bm25(page_fts, 5.0, 1.0) LIMIT ?5",
        )?;
        let site = site_filter(q);
        let rows = st.query_map(
            params![expr, self.profile, from, to, CANDIDATES, site],
            |r| {
                let bm25: f64 = r.get(4)?;
                let read_at: i64 = r.get(3)?;
                Ok(MemoryHit {
                    url: r.get(0)?,
                    title: r.get(1)?,
                    heading: String::new(),
                    passage: None,
                    snippet: r.get(2)?,
                    read_at,
                    dwell_ms: 0,
                    // A page-text hit only says the words were somewhere on the page.
                    score: score(-bm25 * 0.8, 0, read_at, now),
                })
            },
        )?;
        let mut out = vec![];
        for r in rows {
            let hit = r?;
            if q.site
                .as_deref()
                .is_none_or(|s| site_matches(&host_of(&hit.url), s))
            {
                out.push(hit);
            }
        }
        Ok(out)
    }

    fn recent_passages(&self, q: &MemoryQuery, from: i64, to: i64) -> Result<Vec<MemoryHit>> {
        let mut st = self.conn.prepare_cached(
            "SELECT p.url, p.title, p.heading, p.body, p.last_read, p.dwell_ms, p.site
             FROM passages p
             WHERE p.profile = ?1 AND p.last_read >= ?2 AND p.last_read < ?3
               AND EXISTS(SELECT 1 FROM history h WHERE h.profile = p.profile AND h.url = p.url)
               AND (?5 = '' OR instr('.' || p.site || '.', '.' || ?5 || '.') > 0)
             ORDER BY p.last_read DESC, p.dwell_ms DESC LIMIT ?4",
        )?;
        let rows = st.query_map(
            params![self.profile, from, to, CANDIDATES * 5, site_filter(q)],
            |r| {
                let body: String = r.get(3)?;
                let read_at: i64 = r.get(4)?;
                let site: String = r.get(6)?;
                Ok((
                    site,
                    MemoryHit {
                        url: r.get(0)?,
                        title: r.get(1)?,
                        heading: r.get(2)?,
                        snippet: preview(&body),
                        passage: Some(body),
                        read_at,
                        dwell_ms: r.get(5)?,
                        // Newest first: the score is the time itself.
                        score: read_at as f64,
                    },
                ))
            },
        )?;
        let mut out = vec![];
        for r in rows {
            let (site, hit) = r?;
            if q.site.as_deref().is_none_or(|s| site_matches(&site, s)) {
                out.push(hit);
            }
        }
        Ok(out)
    }

    /// The bar's "Words on page" group: `query` as the user typed it, understood by
    /// [`parse_query`], as `PageMatch`es whose `open_url` scrolls to the passage.
    pub fn search_read(
        &self,
        query: &str,
        now: i64,
        utc_offset: i32,
        limit: usize,
    ) -> Result<Vec<PageMatch>> {
        let q = parse_query(query, now, utc_offset);
        Ok(self
            .search_memory(&q, now, limit)?
            .into_iter()
            .map(|h| PageMatch {
                open_url: h.open_url(),
                url: h.url,
                title: h.title,
                snippet: h.snippet,
            })
            .collect())
    }
}

/// Text match first; a passage read longer and a page read more recently rise a little.
fn score(text: f64, dwell_ms: u32, read_at: i64, now: i64) -> f64 {
    let dwell = 0.3 * (1.0 + f64::from(dwell_ms) / 1000.0).ln();
    let age_days = ((now - read_at).max(0) as f64) / DAY as f64;
    text + dwell + 0.5 * (-age_days / 30.0).exp()
}

/// `a` should replace `b` as a page's hit: passages beat page text, then the higher score.
fn better(a: &MemoryHit, b: &MemoryHit) -> bool {
    match (a.passage.is_some(), b.passage.is_some()) {
        (true, false) => true,
        (false, true) => false,
        _ => a.score > b.score || (a.score == b.score && a.read_at > b.read_at),
    }
}

fn preview(body: &str) -> String {
    let cut = cut_chars(body, 160);
    if cut.len() < body.len() {
        format!("{cut}…")
    } else {
        cut.to_owned()
    }
}

// MARK: - Jumping to a passage

/// Characters a text directive may keep as they are: unreserved, minus `-` (the directive's own
/// separator).
fn directive_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `url` with a text fragment that makes WebKit scroll to and highlight `passage`: the whole
/// passage when it is short, else its first and last six words. An existing fragment is kept,
/// an existing text directive replaced.
pub fn jump_url(url: &str, passage: &str) -> String {
    let words: Vec<&str> = passage.split_whitespace().collect();
    if words.is_empty() {
        return url.to_owned();
    }
    let directive = if words.len() <= 12 {
        directive_encode(&words.join(" "))
    } else {
        format!(
            "{},{}",
            directive_encode(&words[..6].join(" ")),
            directive_encode(&words[words.len() - 6..].join(" "))
        )
    };
    let base = url.split_once(":~:").map_or(url, |(b, _)| b);
    if base.contains('#') {
        format!("{base}:~:text={directive}")
    } else {
        format!("{base}#:~:text={directive}")
    }
}

// MARK: - Understanding the query

/// Words that carry no meaning in "that article I read about X", dropped unless nothing is left.
const FILLER: &[&str] = &[
    "a",
    "an",
    "the",
    "that",
    "this",
    "those",
    "these",
    "i",
    "me",
    "my",
    "we",
    "read",
    "reading",
    "saw",
    "seen",
    "see",
    "looked",
    "found",
    "remember",
    "about",
    "article",
    "articles",
    "page",
    "pages",
    "post",
    "blog",
    "thing",
    "something",
    "stuff",
    "where",
    "what",
    "which",
    "was",
    "were",
    "is",
    "it",
    "of",
    "with",
    "some",
    "one",
    "there",
    "had",
    "did",
    "talking",
    "said",
    "says",
    "say",
    "does",
    "do",
    "tell",
    "explain",
    "and",
    "or",
    "to",
    "for",
];

const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

const WEEKDAYS: [&str; 7] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];

fn month_index(w: &str) -> Option<usize> {
    MONTHS
        .iter()
        .position(|m| *m == w || (w.len() == 3 && m.starts_with(w) && w != "may"))
        .or_else(|| (w == "may").then_some(4))
}

fn weekday_index(w: &str) -> Option<usize> {
    WEEKDAYS
        .iter()
        .position(|d| *d == w || (w.len() == 3 && d.starts_with(w)))
}

fn small_number(w: &str) -> Option<i64> {
    if let Ok(n) = w.parse::<i64>() {
        return (1..=365).contains(&n).then_some(n);
    }
    [
        "a", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
    ]
    .iter()
    .position(|x| *x == w)
    .map(|i| (i as i64).max(1))
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// (year, month 1–12, day) for days since 1970-01-01.
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Local-time calendar arithmetic for one fixed UTC offset.
struct Clock {
    now: i64,
    off: i64,
}

impl Clock {
    /// Local days since 1970-01-01 for `now`.
    fn today(&self) -> i64 {
        (self.now + self.off).div_euclid(DAY)
    }
    /// Unix seconds at the start of local day `d`.
    fn start_of(&self, d: i64) -> i64 {
        d * DAY - self.off
    }
    fn month_start(&self, y: i64, m: i64) -> i64 {
        self.start_of(days_from_civil(y, m, 1))
    }
    fn ymd(&self) -> (i64, i64, i64) {
        civil_from_days(self.today())
    }
    /// Monday of this local week.
    fn week_start(&self) -> i64 {
        let d = self.today();
        // 1970-01-01 was a Thursday (index 3 with Monday = 0).
        d - (d + 3).rem_euclid(7)
    }
}

fn add_months(y: i64, m: i64, delta: i64) -> (i64, i64) {
    let total = y * 12 + (m - 1) + delta;
    (total.div_euclid(12), total.rem_euclid(12) + 1)
}

/// Turns what the user typed into words, phrases, a site and a time range. `utc_offset` is the
/// local zone's offset east of UTC in seconds; `now` is Unix seconds.
pub fn parse_query(input: &str, now: i64, utc_offset: i32) -> MemoryQuery {
    let clock = Clock {
        now,
        off: i64::from(utc_offset),
    };
    let mut q = MemoryQuery::default();
    // Quoted phrases first ("…" or “…”).
    let mut rest = String::new();
    let mut phrase: Option<String> = None;
    for c in input.chars() {
        match (c, &mut phrase) {
            ('"' | '\u{201c}' | '\u{201d}', None) => phrase = Some(String::new()),
            ('"' | '\u{201c}' | '\u{201d}', Some(p)) => {
                let p = tidy(p).to_lowercase();
                if p.chars().any(char::is_alphanumeric) {
                    q.phrases.push(p);
                }
                phrase = None;
                rest.push(' ');
            }
            (c, Some(p)) => p.push(c),
            (c, None) => rest.push(c),
        }
    }
    if let Some(p) = phrase {
        rest.push(' ');
        rest.push_str(&p);
    }
    let tokens: Vec<String> = rest
        .split_whitespace()
        .map(|t| {
            t.trim_matches(|c: char| !c.is_alphanumeric() && c != '.' && c != ':')
                .trim_end_matches('.')
                .to_lowercase()
        })
        .filter(|t| !t.is_empty())
        .collect();
    let range = |q: &mut MemoryQuery, from: i64, to: i64| {
        q.from = Some(from);
        q.to = Some(to.min(now + 1));
    };
    let mut kept: Vec<String> = vec![];
    let mut i = 0;
    while i < tokens.len() {
        let t = tokens[i].as_str();
        let next = tokens.get(i + 1).map(String::as_str);
        let next2 = tokens.get(i + 2).map(String::as_str);
        // site:x, on x.y, from x.y, at x.y
        if let Some(s) = t.strip_prefix("site:") {
            if !s.is_empty() {
                q.site = Some(s.trim_start_matches("www.").to_owned());
            }
            i += 1;
            continue;
        }
        if matches!(t, "on" | "from" | "at")
            && let Some(n) = next
            && n.contains('.')
            && n.split('.')
                .all(|l| !l.is_empty() && l.chars().all(|c| c.is_alphanumeric() || c == '-'))
        {
            q.site = Some(n.trim_start_matches("www.").to_owned());
            i += 2;
            continue;
        }
        let today = clock.today();
        match (t, next) {
            ("today", _) => {
                range(&mut q, clock.start_of(today), now + 1);
                i += 1;
                continue;
            }
            ("yesterday", _) => {
                range(&mut q, clock.start_of(today - 1), clock.start_of(today));
                i += 1;
                continue;
            }
            ("recently" | "lately", _) => {
                range(&mut q, now - 7 * DAY, now + 1);
                i += 1;
                continue;
            }
            ("past", Some("week" | "month" | "year")) => {
                let days = match next {
                    Some("week") => 7,
                    Some("month") => 30,
                    _ => 365,
                };
                range(&mut q, now - days * DAY, now + 1);
                i += 2;
                continue;
            }
            ("this" | "last", Some("week")) => {
                let ws = clock.week_start();
                if t == "this" {
                    range(&mut q, clock.start_of(ws), now + 1);
                } else {
                    range(&mut q, clock.start_of(ws - 7), clock.start_of(ws));
                }
                i += 2;
                continue;
            }
            ("this" | "last", Some("month")) => {
                let (y, m, _) = clock.ymd();
                if t == "this" {
                    range(&mut q, clock.month_start(y, m), now + 1);
                } else {
                    let (py, pm) = add_months(y, m, -1);
                    range(&mut q, clock.month_start(py, pm), clock.month_start(y, m));
                }
                i += 2;
                continue;
            }
            ("this" | "last", Some("year")) => {
                let (y, _, _) = clock.ymd();
                if t == "this" {
                    range(&mut q, clock.month_start(y, 1), now + 1);
                } else {
                    range(&mut q, clock.month_start(y - 1, 1), clock.month_start(y, 1));
                }
                i += 2;
                continue;
            }
            _ => {}
        }
        // "3 days ago", "two weeks ago", "a month ago"
        if let (Some(n), Some(unit), Some("ago")) = (small_number(t), next, next2) {
            let unit = unit.trim_end_matches('s');
            let span = match unit {
                "day" => Some(DAY),
                "week" => Some(7 * DAY),
                "month" => Some(30 * DAY),
                _ => None,
            };
            if let Some(span) = span {
                if unit == "day" {
                    // That local day, give or take one.
                    let d = today - n;
                    range(&mut q, clock.start_of(d - 1), clock.start_of(d + 2));
                } else {
                    range(&mut q, now - (n + 1) * span, now - (n - 1) * span);
                }
                i += 3;
                continue;
            }
        }
        // "in march", "last march", "this march"
        if matches!(t, "in" | "last" | "this" | "during")
            && let Some(m) = next.and_then(month_index)
        {
            let (y, cm, _) = clock.ymd();
            let m = m as i64 + 1;
            let year = if m < cm || (m == cm && t != "last") {
                y
            } else {
                y - 1
            };
            let (ny, nm) = add_months(year, m, 1);
            range(
                &mut q,
                clock.month_start(year, m),
                clock.month_start(ny, nm),
            );
            i += 2;
            continue;
        }
        // "on monday", "last friday"
        if matches!(t, "on" | "last")
            && let Some(wd) = next.and_then(weekday_index)
        {
            let dow = (today + 3).rem_euclid(7);
            let mut back = (dow - wd as i64).rem_euclid(7);
            if back == 0 {
                back = 7;
            }
            let d = today - back;
            range(&mut q, clock.start_of(d), clock.start_of(d + 1));
            i += 2;
            continue;
        }
        kept.push(t.to_owned());
        i += 1;
    }
    let meaningful: Vec<String> = kept
        .iter()
        .filter(|w| {
            !FILLER.contains(&w.as_str())
                && !matches!(w.as_str(), "on" | "in" | "from" | "at" | "last" | "ago")
        })
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .map(|w| w.trim_end_matches(':').to_owned())
        .collect();
    q.words =
        if meaningful.is_empty() && q.phrases.is_empty() && q.site.is_none() && q.from.is_none() {
            // Nothing but filler: search for it as typed rather than for nothing.
            kept.into_iter()
                .filter(|w| w.chars().any(char::is_alphanumeric))
                .collect()
        } else {
            meaningful
        };
    q
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Visit;

    /// 2026-12-06 12:00 UTC, a Sunday.
    const NOW: i64 = 1_796_558_400;

    fn ymd(y: i64, m: i64, d: i64) -> i64 {
        days_from_civil(y, m, d) * DAY
    }

    fn db_with(urls: &[(&str, i64)]) -> HistoryDb {
        let mut d = HistoryDb::open_in_memory("p").unwrap();
        for (u, at) in urls {
            d.record_visit(
                &Visit {
                    url: u,
                    title: "t",
                    at: *at,
                },
                false,
            )
            .unwrap();
        }
        d
    }

    fn p(text: &str, ms: u32) -> Passage {
        Passage {
            text: text.into(),
            heading: None,
            dwell_ms: ms,
        }
    }

    const ENZYME: &str = "The engineered enzyme breaks the carbon fluorine bond in PFAS at room temperature, \
        which no natural enzyme was known to do.";
    const BREAD: &str = "Let the sourdough rest overnight in the fridge so the crumb opens up and the crust browns well.";

    #[test]
    fn non_public_hosts_are_never_recorded() {
        for u in [
            "http://localhost/a",
            "http://192.168.1.1/",
            "http://nas.local/",
            "http://wiki/",
            "http://[::1]/",
        ] {
            let mut d = db_with(&[(u, NOW)]);
            assert_eq!(
                d.record_passages(u, "t", &[p(ENZYME, 1000)], NOW, false)
                    .unwrap(),
                0,
                "{u}"
            );
            assert!(
                !d.record_page_text(u, "t", "words", NOW, false).unwrap(),
                "{u}"
            );
        }
    }

    #[test]
    fn one_site_gets_a_daily_cap_of_distinct_pages() {
        let urls: Vec<String> = (0..=SITE_URLS_PER_DAY)
            .map(|i| format!("https://busy.example/{i}"))
            .collect();
        let mut d = db_with(&urls.iter().map(|u| (u.as_str(), NOW)).collect::<Vec<_>>());
        for u in &urls[..SITE_URLS_PER_DAY as usize] {
            assert_eq!(
                d.record_passages(u, "t", &[p(ENZYME, 1000)], NOW, false)
                    .unwrap(),
                1
            );
        }
        let over = &urls[SITE_URLS_PER_DAY as usize];
        assert_eq!(
            d.record_passages(over, "t", &[p(ENZYME, 1000)], NOW, false)
                .unwrap(),
            0
        );
        // A page already kept still updates, and the next day starts over.
        assert_eq!(
            d.record_passages(&urls[0], "t", &[p(ENZYME, 2000)], NOW, false)
                .unwrap(),
            1
        );
        assert_eq!(
            d.record_passages(over, "t", &[p(ENZYME, 1000)], NOW + 2 * DAY, false)
                .unwrap(),
            1
        );
    }

    #[test]
    fn the_oldest_passages_go_when_all_of_them_outgrow_the_cap() {
        let mut d = db_with(&[
            ("https://a.example/1", NOW),
            ("https://a.example/2", NOW),
            ("https://a.example/3", NOW),
        ]);
        for (i, u) in [
            "https://a.example/1",
            "https://a.example/2",
            "https://a.example/3",
        ]
        .iter()
        .enumerate()
        {
            d.record_passages(u, "t", &[p(ENZYME, 1000)], NOW + i as i64, false)
                .unwrap();
        }
        let tx = d.conn.transaction().unwrap();
        prune_passages(&tx, "p", 2 * ENZYME.len() as i64).unwrap();
        tx.commit().unwrap();
        assert_eq!(d.count("passages"), 2);
        assert!(!d.has_passages("https://a.example/1"));
        assert!(d.has_passages("https://a.example/3"));
    }

    #[test]
    fn clearing_passages_keeps_history_and_page_text() {
        let u = "https://a.example/x";
        let mut d = db_with(&[(u, NOW)]);
        d.record_passages(u, "t", &[p(ENZYME, 1000)], NOW, false)
            .unwrap();
        d.record_page_text(u, "t", "words", NOW, false).unwrap();
        assert_eq!(d.clear_passages().unwrap(), 1);
        assert_eq!(d.count("passages"), 0);
        assert_eq!((d.count("history"), d.count("pages")), (1, 1));
        assert!(d.search_read("enzyme", NOW, 0, 5).unwrap().is_empty());
    }

    #[test]
    fn now_constant_is_the_sunday_it_claims() {
        assert_eq!(NOW, ymd(2026, 12, 6) + 12 * 3600);
        assert_eq!(civil_from_days(NOW / DAY), (2026, 12, 6));
        assert_eq!((NOW / DAY + 3).rem_euclid(7), 6, "Sunday");
    }

    #[test]
    fn civil_round_trip() {
        for d in [-1000, 0, 59, 60, 365, 10_957, 20_000, 20_793] {
            let (y, m, dd) = civil_from_days(d);
            assert_eq!(days_from_civil(y, m, dd), d);
        }
    }

    #[test]
    fn passages_need_a_history_row_and_web_url_and_not_private() {
        let mut d = db_with(&[("https://a.test/x", 10)]);
        assert_eq!(
            d.record_passages("https://a.test/x", "A", &[p(ENZYME, 5000)], 20, true)
                .unwrap(),
            0
        );
        assert_eq!(
            d.record_passages(
                "https://unvisited.test/",
                "A",
                &[p(ENZYME, 5000)],
                20,
                false
            )
            .unwrap(),
            0
        );
        assert_eq!(
            d.record_passages("file:///x", "A", &[p(ENZYME, 5000)], 20, false)
                .unwrap(),
            0
        );
        assert_eq!(d.count("passages"), 0);
        assert_eq!(
            d.record_passages("https://a.test/x", "A", &[p(ENZYME, 5000)], 20, false)
                .unwrap(),
            1
        );
        assert_eq!(d.count("passages"), 1);
    }

    #[test]
    fn short_passages_skipped_long_cut_and_whitespace_collapsed() {
        let mut d = db_with(&[("https://a.test/", 10)]);
        let long = "word ".repeat(1000);
        let n = d
            .record_passages(
                "https://a.test/",
                "A",
                &[
                    p("too short", 9000),
                    p(&long, 9000),
                    p(
                        "  spaced\n\n out   text that is long enough to keep around  ",
                        1,
                    ),
                ],
                20,
                false,
            )
            .unwrap();
        assert_eq!(n, 2);
        let bodies: Vec<String> = d
            .conn
            .prepare("SELECT body FROM passages ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(bodies[0].chars().count(), PASSAGE_MAX_CHARS);
        assert_eq!(
            bodies[1],
            "spaced out text that is long enough to keep around"
        );
    }

    #[test]
    fn rereading_keeps_longer_dwell_and_newest_time() {
        let mut d = db_with(&[("https://a.test/", 10)]);
        d.record_passages("https://a.test/", "A", &[p(ENZYME, 8000)], 100, false)
            .unwrap();
        d.record_passages(
            "https://a.test/",
            "A",
            &[p(&ENZYME.to_uppercase(), 3000)],
            200,
            false,
        )
        .unwrap();
        assert_eq!(
            d.count("passages"),
            1,
            "same text in another case is the same passage"
        );
        let (dwell, first, last): (u32, i64, i64) = d
            .conn
            .query_row(
                "SELECT dwell_ms, first_read, last_read FROM passages",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!((dwell, first, last), (8000, 100, 200));
    }

    #[test]
    fn page_budget_stops_new_passages_but_known_ones_update() {
        let mut d = db_with(&[("https://a.test/", 10)]);
        let chunk = |i: usize| format!("{i} {}", "x".repeat(1990));
        let mut n = 0;
        for i in 0..80 {
            n += d
                .record_passages("https://a.test/", "A", &[p(&chunk(i), 1)], 20, false)
                .unwrap();
        }
        assert!(
            n * 2000 <= PAGE_PASSAGE_CAP && n >= PAGE_PASSAGE_CAP / 2000 - 1,
            "{n}"
        );
        assert_eq!(
            d.record_passages("https://a.test/", "A", &[p(&chunk(0), 99_000)], 30, false)
                .unwrap(),
            1
        );
    }

    #[test]
    fn at_most_forty_per_call() {
        let mut d = db_with(&[("https://a.test/", 10)]);
        let many: Vec<Passage> = (0..100)
            .map(|i| {
                p(
                    &format!("passage number {i} with enough words to keep it"),
                    1,
                )
            })
            .collect();
        assert_eq!(
            d.record_passages("https://a.test/", "A", &many, 20, false)
                .unwrap(),
            PASSAGES_PER_CALL
        );
    }

    #[test]
    fn deleting_history_removes_passages_and_pruning_too() {
        let mut d = db_with(&[
            ("https://a.test/", NOW),
            ("https://b.test/", NOW - 200 * DAY),
        ]);
        d.record_passages("https://a.test/", "A", &[p(ENZYME, 1)], NOW, false)
            .unwrap();
        d.record_passages("https://b.test/", "B", &[p(BREAD, 1)], NOW, false)
            .unwrap();
        d.delete_url("https://a.test/").unwrap();
        assert_eq!(d.count("passages"), 1);
        d.prune(crate::RETENTION_DAYS, NOW).unwrap();
        assert_eq!(d.count("passages"), 0);
        d.conn
            .execute(
                "INSERT INTO passage_fts(passage_fts, rank) VALUES('integrity-check', 1)",
                [],
            )
            .unwrap();
    }

    #[test]
    fn clear_range_removes_its_passages() {
        let mut d = db_with(&[("https://a.test/", NOW - 3 * DAY), ("https://b.test/", NOW)]);
        d.record_passages(
            "https://a.test/",
            "A",
            &[p(ENZYME, 1)],
            NOW - 3 * DAY,
            false,
        )
        .unwrap();
        d.record_passages("https://b.test/", "B", &[p(BREAD, 1)], NOW, false)
            .unwrap();
        d.clear_range(NOW - 4 * DAY, NOW - DAY).unwrap();
        let hits = d
            .search_memory(&parse_query("enzyme", NOW, 0), NOW, 5)
            .unwrap();
        assert!(hits.is_empty());
        assert_eq!(
            d.search_memory(&parse_query("sourdough", NOW, 0), NOW, 5)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn passages_are_per_profile() {
        let dir = crate::db::tests::tempdir();
        let path = dir.join("h.db");
        let mut a = HistoryDb::open(&path, "a").unwrap();
        let b = HistoryDb::open(&path, "b").unwrap();
        a.record_visit(
            &Visit {
                url: "https://s.test/",
                title: "t",
                at: NOW,
            },
            false,
        )
        .unwrap();
        a.record_passages("https://s.test/", "t", &[p(ENZYME, 1)], NOW, false)
            .unwrap();
        assert!(
            b.search_memory(&parse_query("enzyme", NOW, 0), NOW, 5)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            a.search_memory(&parse_query("enzyme", NOW, 0), NOW, 5)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn old_file_without_passage_tables_gains_them() {
        let dir = crate::db::tests::tempdir();
        let path = dir.join("h.db");
        {
            let d = HistoryDb::open(&path, "p").unwrap();
            d.conn
                .execute_batch("DROP TABLE passage_fts; DROP TABLE passages;")
                .unwrap();
        }
        let mut d = HistoryDb::open(&path, "p").unwrap();
        d.record_visit(
            &Visit {
                url: "https://a.test/",
                title: "t",
                at: NOW,
            },
            false,
        )
        .unwrap();
        assert_eq!(
            d.record_passages("https://a.test/", "t", &[p(ENZYME, 1)], NOW, false)
                .unwrap(),
            1
        );
        let v: i32 = d
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            v,
            crate::db::SCHEMA_VERSION,
            "no version bump, so older builds still open the file"
        );
    }

    #[test]
    fn finds_the_passage_by_words_from_its_middle() {
        let mut d = db_with(&[
            ("https://news.test/pfas", NOW - DAY),
            ("https://food.test/bread", NOW - DAY),
        ]);
        d.record_passages(
            "https://news.test/pfas",
            "Science news",
            &[p(BREAD, 1000), p(ENZYME, 30_000)],
            NOW - DAY,
            false,
        )
        .unwrap();
        d.record_passages(
            "https://food.test/bread",
            "Baking",
            &[p(BREAD, 1000)],
            NOW - DAY,
            false,
        )
        .unwrap();
        let hits = d
            .search_memory(&parse_query("carbon fluorine", NOW, 0), NOW, 5)
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].url, "https://news.test/pfas");
        assert_eq!(hits[0].passage.as_deref(), Some(ENZYME));
        assert!(hits[0].snippet.to_lowercase().contains("fluorine"));
    }

    #[test]
    fn natural_question_with_filler_still_finds_it() {
        let mut d = db_with(&[("https://news.test/pfas", NOW - DAY)]);
        d.record_passages(
            "https://news.test/pfas",
            "Science news",
            &[p(ENZYME, 30_000)],
            NOW - DAY,
            false,
        )
        .unwrap();
        let hits = d
            .search_memory(
                &parse_query("that article I read about the PFAS enzyme", NOW, 0),
                NOW,
                5,
            )
            .unwrap();
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn one_hit_per_page_with_its_best_passage() {
        let mut d = db_with(&[("https://a.test/", NOW)]);
        let weak =
            "A short mention of enzyme chemistry in passing, nothing more to it than that really.";
        d.record_passages(
            "https://a.test/",
            "A",
            &[p(weak, 1000), p(ENZYME, 60_000)],
            NOW,
            false,
        )
        .unwrap();
        let hits = d
            .search_memory(&parse_query("enzyme", NOW, 0), NOW, 5)
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].passage.as_deref(), Some(ENZYME));
    }

    #[test]
    fn longer_reading_ranks_higher_when_text_ties() {
        let mut d = db_with(&[("https://skim.test/", NOW), ("https://deep.test/", NOW)]);
        d.record_passages("https://skim.test/", "T", &[p(ENZYME, 1_500)], NOW, false)
            .unwrap();
        d.record_passages("https://deep.test/", "T", &[p(ENZYME, 120_000)], NOW, false)
            .unwrap();
        let hits = d
            .search_memory(&parse_query("enzyme", NOW, 0), NOW, 5)
            .unwrap();
        assert_eq!(hits[0].url, "https://deep.test/");
    }

    #[test]
    fn site_filter_by_label_or_host_and_host_words_match() {
        let mut d = db_with(&[
            ("https://github.com/x/pfas", NOW),
            ("https://blog.test/pfas", NOW),
        ]);
        d.record_passages(
            "https://github.com/x/pfas",
            "Repo",
            &[p(ENZYME, 1)],
            NOW,
            false,
        )
        .unwrap();
        d.record_passages(
            "https://blog.test/pfas",
            "Blog",
            &[p(ENZYME, 1)],
            NOW,
            false,
        )
        .unwrap();
        for query in [
            "enzyme site:github",
            "enzyme on github.com",
            "enzyme from www.github.com",
        ] {
            let hits = d
                .search_memory(&parse_query(query, NOW, 0), NOW, 5)
                .unwrap();
            assert_eq!(hits.len(), 1, "{query}");
            assert_eq!(hits[0].url, "https://github.com/x/pfas");
        }
        // "github" as a plain word matches the host column.
        let hits = d
            .search_memory(&parse_query("enzyme github", NOW, 0), NOW, 5)
            .unwrap();
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn time_filter_keeps_only_that_range() {
        let then = ymd(2026, 11, 10) + 3600;
        let mut d = db_with(&[("https://old.test/", then), ("https://new.test/", NOW)]);
        d.record_passages("https://old.test/", "Old", &[p(ENZYME, 1)], then, false)
            .unwrap();
        d.record_passages("https://new.test/", "New", &[p(ENZYME, 1)], NOW, false)
            .unwrap();
        let hits = d
            .search_memory(&parse_query("enzyme last month", NOW, 0), NOW, 5)
            .unwrap();
        assert_eq!(
            hits.iter().map(|h| h.url.as_str()).collect::<Vec<_>>(),
            ["https://old.test/"]
        );
        let hits = d
            .search_memory(&parse_query("enzyme today", NOW, 0), NOW, 5)
            .unwrap();
        assert_eq!(
            hits.iter().map(|h| h.url.as_str()).collect::<Vec<_>>(),
            ["https://new.test/"]
        );
    }

    #[test]
    fn filters_alone_list_what_was_read_newest_first() {
        let mut d = db_with(&[
            ("https://a.test/", NOW - 3600),
            ("https://b.test/", NOW - 60),
        ]);
        d.record_passages("https://a.test/", "A", &[p(ENZYME, 1)], NOW - 3600, false)
            .unwrap();
        d.record_passages("https://b.test/", "B", &[p(BREAD, 1)], NOW - 60, false)
            .unwrap();
        let hits = d
            .search_memory(&parse_query("today", NOW, 0), NOW, 5)
            .unwrap();
        assert_eq!(
            hits.iter().map(|h| h.url.as_str()).collect::<Vec<_>>(),
            ["https://b.test/", "https://a.test/"]
        );
    }

    #[test]
    fn falls_back_to_any_word_when_all_words_find_nothing() {
        let mut d = db_with(&[("https://a.test/", NOW)]);
        d.record_passages("https://a.test/", "A", &[p(ENZYME, 1)], NOW, false)
            .unwrap();
        let hits = d
            .search_memory(&parse_query("enzyme zebra", NOW, 0), NOW, 5)
            .unwrap();
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn page_text_only_pages_still_found_after_passage_hits() {
        let mut d = db_with(&[("https://snap.test/", NOW), ("https://read.test/", NOW)]);
        d.record_page_text("https://snap.test/", "Snap", ENZYME, NOW, false)
            .unwrap();
        d.record_passages("https://read.test/", "Read", &[p(ENZYME, 1)], NOW, false)
            .unwrap();
        d.record_page_text("https://read.test/", "Read", ENZYME, NOW, false)
            .unwrap();
        let hits = d
            .search_memory(&parse_query("fluorine", NOW, 0), NOW, 5)
            .unwrap();
        assert_eq!(hits.len(), 2);
        let read = hits.iter().find(|h| h.url == "https://read.test/").unwrap();
        assert!(read.passage.is_some(), "a page with a passage hit uses it");
        let snap = hits.iter().find(|h| h.url == "https://snap.test/").unwrap();
        assert_eq!(snap.passage, None);
        assert_eq!(snap.open_url(), "https://snap.test/");
    }

    #[test]
    fn operators_and_quotes_are_literal() {
        let mut d = db_with(&[("https://a.test/", NOW)]);
        d.record_passages("https://a.test/", "A", &[p(ENZYME, 1)], NOW, false)
            .unwrap();
        for q in [
            "AND",
            "\"",
            "enzyme OR",
            "NEAR(",
            "-enzyme",
            "enzyme*",
            "(((",
            "title:enzyme",
            "'; DROP TABLE passages; --",
            "\"unclosed phrase",
        ] {
            d.search_memory(&parse_query(q, NOW, 0), NOW, 5)
                .unwrap_or_else(|e| panic!("{q}: {e}"));
        }
        assert_eq!(d.count("passages"), 1);
        assert!(
            d.search_memory(&MemoryQuery::default(), NOW, 5)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn quoted_phrase_must_appear_in_order() {
        let mut d = db_with(&[("https://a.test/", NOW)]);
        d.record_passages("https://a.test/", "A", &[p(ENZYME, 1)], NOW, false)
            .unwrap();
        assert_eq!(
            d.search_memory(&parse_query("\"carbon fluorine bond\"", NOW, 0), NOW, 5)
                .unwrap()
                .len(),
            1
        );
        assert!(
            d.search_memory(&parse_query("\"fluorine carbon bond\"", NOW, 0), NOW, 5)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn search_read_maps_to_page_matches_that_jump() {
        let mut d = db_with(&[("https://a.test/doc", NOW)]);
        d.record_passages("https://a.test/doc", "Doc", &[p(ENZYME, 1)], NOW, false)
            .unwrap();
        let m = d.search_read("fluorine", NOW, 0, 5).unwrap();
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].url, "https://a.test/doc");
        assert!(
            m[0].open_url
                .starts_with("https://a.test/doc#:~:text=The%20engineered%20enzyme"),
            "{}",
            m[0].open_url
        );
    }

    // MARK: jump URLs

    #[test]
    fn jump_url_short_passage_is_whole() {
        assert_eq!(
            jump_url(
                "https://a.test/p",
                "Tomatoes need sun, water - and time & care."
            ),
            "https://a.test/p#:~:text=Tomatoes%20need%20sun%2C%20water%20%2D%20and%20time%20%26%20care."
        );
    }

    #[test]
    fn jump_url_long_passage_is_start_and_end() {
        assert_eq!(
            jump_url("https://a.test/p", ENZYME),
            "https://a.test/p#:~:text=The%20engineered%20enzyme%20breaks%20the%20carbon,natural%20enzyme%20was%20known%20to%20do."
        );
    }

    #[test]
    fn jump_url_keeps_fragment_replaces_old_directive_and_encodes_unicode() {
        assert_eq!(
            jump_url("https://a.test/p#intro", "café crème"),
            "https://a.test/p#intro:~:text=caf%C3%A9%20cr%C3%A8me"
        );
        assert_eq!(
            jump_url("https://a.test/p#:~:text=old", "new words"),
            "https://a.test/p#:~:text=new%20words"
        );
        assert_eq!(jump_url("https://a.test/p", "   "), "https://a.test/p");
    }

    // MARK: parsing

    fn words(q: &str) -> Vec<String> {
        parse_query(q, NOW, 0).words
    }

    #[test]
    fn filler_dropped_but_not_when_nothing_else() {
        assert_eq!(
            words("that article I read about PFAS enzymes"),
            ["pfas", "enzymes"]
        );
        assert_eq!(words("the thing"), ["the", "thing"]);
        assert_eq!(words("rust"), ["rust"]);
        assert!(words("   ").is_empty());
    }

    #[test]
    fn site_forms() {
        assert_eq!(
            parse_query("x site:github", NOW, 0).site.as_deref(),
            Some("github")
        );
        assert_eq!(
            parse_query("x on github.com", NOW, 0).site.as_deref(),
            Some("github.com")
        );
        assert_eq!(
            parse_query("x from www.nature.com", NOW, 0).site.as_deref(),
            Some("nature.com")
        );
        let q = parse_query("article on climate", NOW, 0);
        assert_eq!(q.site, None);
        assert_eq!(q.words, ["climate"]);
    }

    #[test]
    fn day_ranges_follow_the_local_zone() {
        // 2026-12-06 12:00 UTC is 17:30 in India (+05:30).
        let ist = 5 * 3600 + 1800;
        let q = parse_query("today", NOW, ist);
        assert_eq!(q.from, Some(ymd(2026, 12, 6) - i64::from(ist)));
        let q = parse_query("yesterday", NOW, ist);
        assert_eq!(
            (q.from, q.to),
            (
                Some(ymd(2026, 12, 5) - i64::from(ist)),
                Some(ymd(2026, 12, 6) - i64::from(ist))
            )
        );
        // 23:00 on the 5th in New York is still the 5th there.
        let ny = -5 * 3600;
        let q = parse_query("today", ymd(2026, 12, 6) + 4 * 3600, ny);
        assert_eq!(q.from, Some(ymd(2026, 12, 5) + 5 * 3600));
    }

    #[test]
    fn week_month_year_ranges() {
        let q = parse_query("this week", NOW, 0);
        assert_eq!(q.from, Some(ymd(2026, 11, 30)), "Monday");
        let q = parse_query("last week", NOW, 0);
        assert_eq!(
            (q.from, q.to),
            (Some(ymd(2026, 11, 23)), Some(ymd(2026, 11, 30)))
        );
        let q = parse_query("last month", NOW, 0);
        assert_eq!(
            (q.from, q.to),
            (Some(ymd(2026, 11, 1)), Some(ymd(2026, 12, 1)))
        );
        let q = parse_query("this month", NOW, 0);
        assert_eq!(q.from, Some(ymd(2026, 12, 1)));
        let q = parse_query("past week", NOW, 0);
        assert_eq!((q.from, q.to), (Some(NOW - 7 * DAY), Some(NOW + 1)));
        let q = parse_query("last year", NOW, 0);
        assert_eq!(
            (q.from, q.to),
            (Some(ymd(2025, 1, 1)), Some(ymd(2026, 1, 1)))
        );
        let jan = ymd(2027, 1, 15);
        let q = parse_query("last month", jan, 0);
        assert_eq!(
            (q.from, q.to),
            (Some(ymd(2026, 12, 1)), Some(ymd(2027, 1, 1))),
            "across a year"
        );
    }

    #[test]
    fn named_months_and_weekdays() {
        let q = parse_query("in march", NOW, 0);
        assert_eq!(
            (q.from, q.to),
            (Some(ymd(2026, 3, 1)), Some(ymd(2026, 4, 1)))
        );
        let q = parse_query("in december", NOW, 0);
        assert_eq!(
            q.from,
            Some(ymd(2026, 12, 1)),
            "this month when it is this month"
        );
        let q = parse_query("last december", NOW, 0);
        assert_eq!(q.from, Some(ymd(2025, 12, 1)));
        let q = parse_query("in may", NOW, 0);
        assert_eq!(q.from, Some(ymd(2026, 5, 1)));
        let q = parse_query("may contain nuts", NOW, 0);
        assert_eq!(
            (q.from, q.words.clone()),
            (
                None,
                vec!["may".to_string(), "contain".into(), "nuts".into()]
            )
        );
        // Sunday the 6th: "on friday" is the 4th, "last sunday" is a week ago.
        let q = parse_query("on friday", NOW, 0);
        assert_eq!(
            (q.from, q.to),
            (Some(ymd(2026, 12, 4)), Some(ymd(2026, 12, 5)))
        );
        let q = parse_query("last sunday", NOW, 0);
        assert_eq!(q.from, Some(ymd(2026, 11, 29)));
        let q = parse_query("on frida kahlo", NOW, 0);
        assert_eq!(
            (q.from, q.words.clone()),
            (None, vec!["frida".to_string(), "kahlo".into()])
        );
    }

    #[test]
    fn ago_forms() {
        let q = parse_query("3 days ago", NOW, 0);
        assert_eq!(
            (q.from, q.to),
            (Some(ymd(2026, 12, 2)), Some(ymd(2026, 12, 5)))
        );
        let q = parse_query("two weeks ago", NOW, 0);
        assert_eq!((q.from, q.to), (Some(NOW - 21 * DAY), Some(NOW - 7 * DAY)));
        let q = parse_query("a month ago", NOW, 0);
        assert_eq!((q.from, q.to), (Some(NOW - 60 * DAY), Some(NOW)));
        assert!(parse_query("3 apples ago", NOW, 0).from.is_none());
    }

    #[test]
    fn phrases_and_everything_together() {
        let q = parse_query(
            "that \u{201c}carbon fluorine\u{201d} thing on nature.com last week",
            NOW,
            0,
        );
        assert_eq!(q.phrases, ["carbon fluorine"]);
        assert!(q.words.is_empty());
        assert_eq!(q.site.as_deref(), Some("nature.com"));
        assert_eq!(q.from, Some(ymd(2026, 11, 23)));
    }

    #[test]
    fn site_matching() {
        assert!(site_matches("github.com", "github"));
        assert!(site_matches("gist.github.com", "github.com"));
        assert!(site_matches("docs.github.io", "github"));
        assert!(!site_matches("notgithub.com", "github"));
        assert!(!site_matches("github.com", "hub"));
    }

    #[test]
    fn a_site_filter_finds_its_pages_behind_many_better_matches() {
        let mut d = HistoryDb::open_in_memory("p").unwrap();
        let mut read = |url: &str, n: usize| {
            d.record_visit(
                &crate::Visit {
                    url,
                    title: "",
                    at: NOW,
                },
                false,
            )
            .unwrap();
            let text = format!(
                "{}and some words to make passage number {n} long enough",
                "enzyme ".repeat(if n == 0 { 1 } else { 9 })
            );
            let p = Passage {
                text,
                heading: None,
                dwell_ms: 5000,
            };
            d.record_passages(url, "", &[p], NOW, false).unwrap();
        };
        for n in 1..=300 {
            read(&format!("https://site{n}.test/"), n);
        }
        read("https://docs.github.com/x", 0);
        let q = parse_query("enzyme site:github.com", NOW, 0);
        let hits = d.search_memory(&q, NOW, 5).unwrap();
        assert_eq!(hits.len(), 1, "{q:?}");
        assert_eq!(hits[0].url, "https://docs.github.com/x");
    }

    #[test]
    fn passages_left_by_an_older_version_go_at_the_next_start() {
        let mut d = HistoryDb::open_in_memory("p").unwrap();
        let url = "https://a.test/";
        d.record_visit(
            &crate::Visit {
                url,
                title: "",
                at: NOW,
            },
            false,
        )
        .unwrap();
        let p = Passage {
            text: "enzyme ".repeat(20),
            heading: None,
            dwell_ms: 5000,
        };
        d.record_passages(url, "", &[p], NOW, false).unwrap();
        // 1.3 clears history without knowing about passages.
        d.conn.execute("DELETE FROM history", []).unwrap();
        assert!(d.has_passages(url));
        assert_eq!(d.drop_leftovers().unwrap(), 1);
        assert!(!d.has_passages(url));
    }

    /// How long deleting a full store takes: `cargo test --release -p onyx-history -- --ignored full_store`.
    #[test]
    #[ignore = "timing"]
    fn deleting_a_full_store() {
        let dir = std::env::temp_dir().join(format!("onyx-full-{}", std::process::id()));
        let mut d = HistoryDb::open(&dir.join("h.db"), "p").unwrap();
        for n in 0..600 {
            let url = format!("https://s{}.test/{n}", n % 50);
            d.record_visit(
                &crate::Visit {
                    url: &url,
                    title: "",
                    at: NOW,
                },
                false,
            )
            .unwrap();
            let ps: Vec<Passage> = (0..40)
                .map(|i| Passage {
                    text: (0..330)
                        .map(|w| format!("w{} ", (n * 31 + i * 7 + w * w) % 9000))
                        .collect(),
                    heading: None,
                    dwell_ms: 5000,
                })
                .collect();
            d.record_passages(&url, "", &ps, NOW, false).unwrap();
        }
        let t = std::time::Instant::now();
        let hits = d
            .search_memory(&parse_query("w12 w40", NOW, 0), NOW, 5)
            .unwrap()
            .len();
        let search = t.elapsed();
        let t = std::time::Instant::now();
        let n = d.clear_passages().unwrap();
        println!(
            "search {search:?} ({hits}), deleted {n} in {:?}",
            t.elapsed()
        );
        // The index works after a wipe.
        let p = Passage {
            text: "enzyme ".repeat(20),
            heading: None,
            dwell_ms: 5000,
        };
        d.record_passages("https://s1.test/1", "", &[p], NOW, false)
            .unwrap();
        let q = parse_query("enzyme", NOW, 0);
        assert_eq!(d.search_memory(&q, NOW, 5).unwrap().len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
