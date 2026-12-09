//! Onyx Docs in the history database: a `docs` table with its own full-text index, kept apart from
//! page text so clearing browsing data never forgets a document, and docs never appear as pages.

use crate::{HistoryDb, Result};
use rusqlite::params;

/// A document the search found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocMatch {
    pub uuid: String,
    pub title: String,
    pub snippet: String,
}

fn match_expression(query: &str) -> Option<String> {
    let terms: Vec<String> = query
        .split_whitespace()
        .filter(|w| w.chars().any(char::is_alphanumeric))
        .map(|w| format!("\"{}\"*", w.replace('"', "\"\"")))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

impl HistoryDb {
    fn ensure_docs(&self) -> Result<()> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS docs(
               id INTEGER PRIMARY KEY, profile TEXT NOT NULL, uuid TEXT NOT NULL, title TEXT NOT NULL DEFAULT '',
               body TEXT NOT NULL DEFAULT '', saved_at INTEGER NOT NULL, UNIQUE(profile,uuid));
             CREATE VIRTUAL TABLE IF NOT EXISTS docs_fts USING fts5(title, body, content='docs', content_rowid='id',
               tokenize='unicode61 remove_diacritics 2');
             CREATE TRIGGER IF NOT EXISTS docs_ai AFTER INSERT ON docs BEGIN
               INSERT INTO docs_fts(rowid,title,body) VALUES(new.id,new.title,new.body); END;
             CREATE TRIGGER IF NOT EXISTS docs_ad AFTER DELETE ON docs BEGIN
               INSERT INTO docs_fts(docs_fts,rowid,title,body) VALUES('delete',old.id,old.title,old.body); END;
             CREATE TRIGGER IF NOT EXISTS docs_au AFTER UPDATE ON docs BEGIN
               INSERT INTO docs_fts(docs_fts,rowid,title,body) VALUES('delete',old.id,old.title,old.body);
               INSERT INTO docs_fts(rowid,title,body) VALUES(new.id,new.title,new.body); END;",
        )?;
        Ok(())
    }

    /// Stores (or replaces) a document's title and plain text.
    pub fn index_doc(&mut self, uuid: &str, title: &str, text: &str, now: i64) -> Result<()> {
        self.ensure_docs()?;
        self.conn.execute(
            "INSERT INTO docs(profile,uuid,title,body,saved_at) VALUES(?1,?2,?3,?4,?5)
             ON CONFLICT(profile,uuid) DO UPDATE SET title=?3, body=?4, saved_at=?5",
            params![self.profile, uuid, title, text, now],
        )?;
        Ok(())
    }

    pub fn remove_doc(&mut self, uuid: &str) -> Result<()> {
        self.ensure_docs()?;
        self.conn.execute(
            "DELETE FROM docs WHERE profile=?1 AND uuid=?2",
            params![self.profile, uuid],
        )?;
        Ok(())
    }

    /// Documents whose title or text holds every word as a prefix, best bm25 first (title weighted).
    pub fn search_docs(&self, query: &str, limit: usize) -> Result<Vec<DocMatch>> {
        let Some(m) = match_expression(query) else {
            return Ok(vec![]);
        };
        self.ensure_docs()?;
        let mut st = self.conn.prepare_cached(
            "SELECT d.uuid, d.title, snippet(docs_fts,-1,'','','…',12) FROM docs_fts JOIN docs d ON d.id = docs_fts.rowid
             WHERE docs_fts MATCH ?1 AND d.profile = ?2 ORDER BY bm25(docs_fts, 5.0, 1.0), d.saved_at DESC LIMIT ?3",
        )?;
        let rows = st.query_map(params![m, self.profile, limit as i64], |r| {
            Ok(DocMatch {
                uuid: r.get(0)?,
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

    #[test]
    fn index_search_replace_remove() {
        let mut d = HistoryDb::open_in_memory("p").unwrap();
        d.index_doc("u1", "Trip plan", "Lisbon in spring", 1)
            .unwrap();
        d.index_doc("u2", "Budget", "rent and food", 2).unwrap();
        assert_eq!(d.search_docs("lisb", 5).unwrap()[0].uuid, "u1");
        assert_eq!(d.search_docs("budget", 5).unwrap()[0].uuid, "u2");
        d.index_doc("u1", "Trip plan", "Porto instead", 3).unwrap();
        assert!(d.search_docs("lisbon", 5).unwrap().is_empty());
        assert_eq!(d.search_docs("porto", 5).unwrap().len(), 1);
        d.remove_doc("u1").unwrap();
        assert!(d.search_docs("porto", 5).unwrap().is_empty());
        assert!(d.search_docs("\"", 5).unwrap().is_empty());
    }
}
