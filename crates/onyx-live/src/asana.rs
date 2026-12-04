//! Asana REST responses: workspaces and tasks.

use serde::Deserialize;
use std::collections::HashSet;
use url::Url;

use crate::source::{LiveEntry, LiveError, asana_task};

fn bad(e: serde_json::Error) -> LiveError {
    LiveError::Failed(format!("unexpected Asana response: {e}"))
}

/// Workspace gids from /users/me?opt_fields=workspaces.
pub(crate) fn workspaces(body: &[u8]) -> Result<Vec<String>, LiveError> {
    #[derive(Deserialize)]
    struct Resp {
        data: User,
    }
    #[derive(Deserialize)]
    struct User {
        workspaces: Vec<Ws>,
    }
    #[derive(Deserialize)]
    struct Ws {
        gid: String,
    }
    let r: Resp = serde_json::from_slice(body).map_err(bad)?;
    Ok(r.data.workspaces.into_iter().map(|w| w.gid).collect())
}

#[derive(Debug, Deserialize)]
pub(crate) struct AsanaTask {
    pub name: String,
    pub permalink_url: Url,
    pub due_on: Option<String>,
    pub completed: Option<bool>,
}

/// Incomplete tasks from /tasks.
pub(crate) fn tasks(body: &[u8]) -> Result<Vec<AsanaTask>, LiveError> {
    #[derive(Deserialize)]
    struct Resp {
        data: Vec<AsanaTask>,
    }
    let r: Resp = serde_json::from_slice(body).map_err(bad)?;
    Ok(r.data
        .into_iter()
        .filter(|t| t.completed != Some(true))
        .collect())
}

/// Due date ascending (ISO dates sort as strings), undated last, task pages only, at most `limit`.
pub(crate) fn rank(mut tasks: Vec<AsanaTask>, limit: usize) -> Vec<LiveEntry> {
    // Stable sort keeps source order among equal dates.
    tasks.sort_by(|a, b| match (&a.due_on, &b.due_on) {
        (Some(x), Some(y)) => x.cmp(y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    });
    let mut seen = HashSet::new();
    tasks
        .into_iter()
        .filter(|t| asana_task(&t.permalink_url) && seen.insert(t.permalink_url.clone()))
        .map(|t| LiveEntry {
            url: t.permalink_url,
            title: t.name,
        })
        .take(limit)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TASKS: &[u8] = br#"{"data":[
      {"name":"Undated","permalink_url":"https://app.asana.com/0/1/10","due_on":null,"completed":false},
      {"name":"Later","permalink_url":"https://app.asana.com/0/1/11","due_on":"2026-12-20","completed":false},
      {"name":"Done","permalink_url":"https://app.asana.com/0/1/12","due_on":"2026-12-01","completed":true},
      {"name":"Soon","permalink_url":"https://app.asana.com/0/1/13","due_on":"2026-12-06"},
      {"name":"A project","permalink_url":"https://app.asana.com/0/1/list","due_on":"2026-12-02"}]}"#;

    #[test]
    fn drops_completed_and_ranks_by_due_then_undated() {
        let titles: Vec<String> = rank(tasks(TASKS).unwrap(), 25)
            .into_iter()
            .map(|e| e.title)
            .collect();
        assert_eq!(titles, ["Soon", "Later", "Undated"]);
    }

    #[test]
    fn rank_respects_limit() {
        assert_eq!(rank(tasks(TASKS).unwrap(), 1).len(), 1);
    }

    #[test]
    fn workspaces_parse() {
        let body = br#"{"data":{"workspaces":[{"gid":"1"},{"gid":"2"}]}}"#;
        assert_eq!(workspaces(body).unwrap(), ["1", "2"]);
    }
}
