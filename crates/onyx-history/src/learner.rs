//! Results learner: query prefix -> chosen result, with decay. Ported from Zen's
//! `ZenUBResultsLearner` (chosen +1 capped at +5; shown but not chosen -1 floored at -5), keyed by
//! the typed query and decayed over time. Lives in the same DB as history.

use crate::{HistoryDb, Result};
use rusqlite::{OptionalExtension, params};
use std::collections::HashMap;

pub const PRIORITIZE_MAX: f64 = 5.0;
pub const DEPRIORITIZE_MAX: f64 = -5.0;
pub const HALF_LIFE_DAYS: f64 = 30.0;
const MAX_QUERY_CHARS: usize = 32;
const EPSILON: f64 = 0.05;
const DAY: f64 = 86_400.0;

/// Result id -> learned score for the typed query. Positive: the user picks it. Negative: skipped.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LearnerScores(pub HashMap<String, f64>);

impl LearnerScores {
    pub fn get(&self, id: &str) -> f64 {
        self.0.get(id).copied().unwrap_or(0.0)
    }
}

fn normalize(query: &str) -> String {
    query
        .trim()
        .to_lowercase()
        .chars()
        .take(MAX_QUERY_CHARS)
        .collect()
}

fn decayed(score: f64, updated: i64, now: i64) -> f64 {
    let age_days = ((now - updated).max(0) as f64) / DAY;
    score * 0.5f64.powf(age_days / HALF_LIFE_DAYS)
}

impl HistoryDb {
    /// Records that `chosen` was picked for `query` out of the `shown` results. `Ok(false)` when
    /// private or when there is nothing to learn from.
    pub fn record_choice(
        &mut self,
        query: &str,
        chosen: &str,
        shown: &[&str],
        now: i64,
        private: bool,
    ) -> Result<bool> {
        let q = normalize(query);
        if private || q.is_empty() || chosen.is_empty() {
            return Ok(false);
        }
        let tx = self.conn.transaction()?;
        {
            let mut get = tx.prepare_cached(
                "SELECT score,updated FROM learner WHERE profile=?1 AND query=?2 AND result=?3",
            )?;
            let mut put = tx.prepare_cached(
                "INSERT INTO learner(profile,query,result,score,updated) VALUES(?1,?2,?3,?4,?5)
                 ON CONFLICT(profile,query,result) DO UPDATE SET score=excluded.score, updated=excluded.updated",
            )?;
            let mut del = tx.prepare_cached(
                "DELETE FROM learner WHERE profile=?1 AND query=?2 AND result=?3",
            )?;
            let mut step = |id: &str, delta: f64| -> rusqlite::Result<()> {
                let cur = get
                    .query_row(params![self.profile, q, id], |r| {
                        Ok(decayed(r.get(0)?, r.get(1)?, now))
                    })
                    .optional()?
                    .unwrap_or(0.0);
                let next = (cur + delta).clamp(DEPRIORITIZE_MAX, PRIORITIZE_MAX);
                if next.abs() < EPSILON {
                    del.execute(params![self.profile, q, id])?;
                } else {
                    put.execute(params![self.profile, q, id, next, now])?;
                }
                Ok(())
            };
            step(chosen, 1.0)?;
            let mut seen = std::collections::HashSet::new();
            for s in shown {
                if *s != chosen && seen.insert(*s) {
                    step(s, -1.0)?;
                }
            }
        }
        tx.commit()?;
        Ok(true)
    }

    /// Decayed scores for rows stored under the typed query (weight 1) or under a query that is a
    /// prefix of it or starts with it (weight 0.5). Summed per result, clamped to +-5.
    pub fn learner_scores(&self, query: &str, now: i64) -> Result<LearnerScores> {
        let q = normalize(query);
        let mut out = HashMap::new();
        if q.is_empty() {
            return Ok(LearnerScores(out));
        }
        let mut st = self.conn.prepare_cached(
            "SELECT query,result,score,updated FROM learner WHERE profile=?1
             AND (substr(?2,1,length(query)) = query OR substr(query,1,length(?2)) = ?2)",
        )?;
        let rows = st.query_map(params![self.profile, q], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, f64>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?;
        for row in rows {
            let (stored, result, score, updated) = row?;
            let w = if stored == q { 1.0 } else { 0.5 };
            *out.entry(result).or_insert(0.0) += w * decayed(score, updated, now);
        }
        for v in out.values_mut() {
            *v = v.clamp(DEPRIORITIZE_MAX, PRIORITIZE_MAX);
        }
        Ok(LearnerScores(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RETENTION_DAYS, Visit};

    const DAY_I: i64 = 86_400;
    fn db() -> HistoryDb {
        HistoryDb::open_in_memory("p").unwrap()
    }

    #[test]
    fn choice_increments_and_caps_at_five() {
        let mut d = db();
        for _ in 0..9 {
            d.record_choice("gh", "cmd:github", &[], 0, false).unwrap();
        }
        assert_eq!(d.learner_scores("gh", 0).unwrap().get("cmd:github"), 5.0);
    }

    #[test]
    fn shown_but_unchosen_goes_negative_and_floors() {
        let mut d = db();
        for _ in 0..9 {
            d.record_choice("gh", "a", &["a", "b", "b"], 0, false)
                .unwrap();
        }
        let s = d.learner_scores("gh", 0).unwrap();
        assert_eq!(s.get("a"), 5.0);
        assert_eq!(s.get("b"), -5.0);
        // First time shown: exactly -1 (duplicates in `shown` count once).
        d.record_choice("zz", "a", &["b", "b"], 0, false).unwrap();
        assert_eq!(d.learner_scores("zz", 0).unwrap().get("b"), -1.0);
    }

    #[test]
    fn choosing_a_deprioritised_result_climbs_back() {
        let mut d = db();
        d.record_choice("q1", "x", &["y"], 0, false).unwrap();
        d.record_choice("q1", "y", &["x"], 0, false).unwrap();
        let s = d.learner_scores("q1", 0).unwrap();
        // y: -1 then +1 -> row removed; x: +1 then -1 -> removed.
        assert_eq!(s.get("x"), 0.0);
        assert_eq!(s.get("y"), 0.0);
        assert_eq!(d.count("learner"), 0);
    }

    #[test]
    fn decay_halves_after_30_days() {
        let mut d = db();
        d.record_choice("gh", "a", &[], 0, false).unwrap();
        d.record_choice("gh", "a", &[], 0, false).unwrap();
        let s = d.learner_scores("gh", 30 * DAY_I).unwrap().get("a");
        assert!((s - 1.0).abs() < 1e-9, "{s}");
        let s = d.learner_scores("gh", 60 * DAY_I).unwrap().get("a");
        assert!((s - 0.5).abs() < 1e-9, "{s}");
    }

    #[test]
    fn prefix_lookup_weights_half() {
        let mut d = db();
        d.record_choice("git", "a", &[], 0, false).unwrap();
        d.record_choice("github", "b", &[], 0, false).unwrap();
        let s = d.learner_scores("gith", 0).unwrap();
        assert_eq!(s.get("a"), 0.5, "stored 'git' is a prefix of typed 'gith'");
        assert_eq!(s.get("b"), 0.5, "stored 'github' starts with typed 'gith'");
        let s = d.learner_scores("git", 0).unwrap();
        assert_eq!(s.get("a"), 1.0);
        assert!(d.learner_scores("xyz", 0).unwrap().0.is_empty());
    }

    #[test]
    fn private_choice_writes_nothing() {
        let mut d = db();
        assert!(!d.record_choice("gh", "a", &["b"], 0, true).unwrap());
        assert_eq!(d.count("learner"), 0);
    }

    #[test]
    fn empty_query_is_ignored_and_long_query_truncated() {
        let mut d = db();
        assert!(!d.record_choice("   ", "a", &[], 0, false).unwrap());
        assert!(!d.record_choice("q", "", &[], 0, false).unwrap());
        let long = "x".repeat(100);
        d.record_choice(&long, "a", &[], 0, false).unwrap();
        let stored: String = d
            .conn
            .query_row("SELECT query FROM learner", [], |r| r.get(0))
            .unwrap();
        assert_eq!(stored.chars().count(), MAX_QUERY_CHARS);
    }

    #[test]
    fn queries_are_case_and_space_insensitive() {
        let mut d = db();
        d.record_choice("  GitHub ", "a", &[], 0, false).unwrap();
        assert_eq!(d.learner_scores("github", 0).unwrap().get("a"), 1.0);
    }

    #[test]
    fn prune_removes_old_learner_rows() {
        let mut d = db();
        let now = 500 * DAY_I;
        d.record_choice("old", "a", &[], now - 150 * DAY_I, false)
            .unwrap();
        d.record_choice("new", "a", &[], now - DAY_I, false)
            .unwrap();
        d.record_visit(
            &Visit {
                url: "https://a.test/",
                title: "t",
                at: now,
            },
            false,
        )
        .unwrap();
        d.prune(RETENTION_DAYS, now).unwrap();
        assert_eq!(d.count("learner"), 1);
    }

    #[test]
    fn learner_is_per_profile() {
        let dir = crate::db::tests::tempdir();
        let p = dir.join("h.db");
        let mut a = HistoryDb::open(&p, "a").unwrap();
        let b = HistoryDb::open(&p, "b").unwrap();
        a.record_choice("gh", "x", &[], 0, false).unwrap();
        assert!(b.learner_scores("gh", 0).unwrap().0.is_empty());
    }
}
