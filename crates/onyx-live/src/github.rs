//! GitHub REST responses: search results (PRs, issues) and notifications.

use serde::Deserialize;
use std::collections::HashSet;
use url::Url;

use crate::source::{LiveEntry, LiveError, LiveKind, github_thread};

fn bad(e: serde_json::Error) -> LiveError {
    LiveError::Failed(format!("unexpected GitHub response: {e}"))
}

/// `{"items":[{"html_url","title"}]}` from /search/issues, deduped, thread URLs only.
pub(crate) fn search_items(body: &[u8], kind: &LiveKind) -> Result<Vec<LiveEntry>, LiveError> {
    #[derive(Deserialize)]
    struct Resp {
        items: Vec<Item>,
        #[serde(default)]
        incomplete_results: bool,
    }
    #[derive(Deserialize)]
    struct Item {
        html_url: String,
        title: String,
    }
    let want: &[&str] = if *kind == LiveKind::GithubPulls {
        &["pull"]
    } else {
        &["issues"]
    };
    let resp: Resp = serde_json::from_slice(body).map_err(bad)?;
    // A timed-out search is a partial list; reconciling on it would close tabs.
    if resp.incomplete_results {
        return Err(LiveError::Failed(
            "GitHub search returned incomplete results".into(),
        ));
    }
    let entries = resp
        .items
        .into_iter()
        .filter_map(|i| {
            Some(LiveEntry {
                url: Url::parse(&i.html_url).ok()?,
                title: i.title,
            })
        })
        .filter(|e| github_thread(&e.url, want))
        .collect();
    Ok(dedupe(entries))
}

/// /notifications: `subject.url` is an API URL; map it to the thread's page.
pub(crate) fn notifications(body: &[u8]) -> Result<Vec<LiveEntry>, LiveError> {
    #[derive(Deserialize)]
    struct Note {
        subject: Subject,
    }
    #[derive(Deserialize)]
    struct Subject {
        title: String,
        url: Option<String>,
    }
    let notes: Vec<Note> = serde_json::from_slice(body).map_err(bad)?;
    let entries = notes
        .into_iter()
        .filter_map(|n| {
            Some(LiveEntry {
                url: html_url(&n.subject.url?)?,
                title: n.subject.title,
            })
        })
        .collect();
    Ok(dedupe(entries))
}

/// api.github.com/repos/o/r/{pulls,issues}/N and /commits/sha to github.com pages.
fn html_url(api: &str) -> Option<Url> {
    let url = Url::parse(api).ok()?;
    if url.host_str() != Some("api.github.com") {
        return None;
    }
    let p: Vec<&str> = url.path_segments()?.collect();
    let ["repos", owner, repo, kind, id] = p[..] else {
        return None;
    };
    let page = match kind {
        "pulls" => "pull",
        "issues" => "issues",
        "commits" => "commit",
        _ => return None,
    };
    Url::parse(&format!("https://github.com/{owner}/{repo}/{page}/{id}")).ok()
}

fn dedupe(entries: Vec<LiveEntry>) -> Vec<LiveEntry> {
    let mut seen = HashSet::new();
    entries
        .into_iter()
        .filter(|e| seen.insert(e.url.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_items_dedupes_and_skips_non_threads() {
        let body = br#"{"items":[
            {"html_url":"https://github.com/o/r/pull/1","title":"One"},
            {"html_url":"https://github.com/o/r/pull/1","title":"One again"},
            {"html_url":"https://github.com/o/r/issues/2","title":"An issue"},
            {"html_url":"https://example.com/o/r/pull/3","title":"Elsewhere"}]}"#;
        let got = search_items(body, &LiveKind::GithubPulls).unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(
            (got[0].url.as_str(), got[0].title.as_str()),
            ("https://github.com/o/r/pull/1", "One")
        );
        assert_eq!(
            search_items(body, &LiveKind::GithubIssues).unwrap().len(),
            1
        );
    }

    #[test]
    fn incomplete_search_results_are_failed() {
        let body = br#"{"incomplete_results":true,"items":[]}"#;
        assert!(matches!(
            search_items(body, &LiveKind::GithubPulls),
            Err(LiveError::Failed(_))
        ));
    }

    #[test]
    fn search_items_rejects_garbage() {
        assert!(matches!(
            search_items(b"<html>", &LiveKind::GithubPulls),
            Err(LiveError::Failed(_))
        ));
    }

    #[test]
    fn notifications_map_api_urls_to_html() {
        let body = br#"[
          {"subject":{"title":"A pr","url":"https://api.github.com/repos/o/r/pulls/12","type":"PullRequest"}},
          {"subject":{"title":"An issue","url":"https://api.github.com/repos/o/r/issues/5","type":"Issue"}},
          {"subject":{"title":"A commit","url":"https://api.github.com/repos/o/r/commits/abc123","type":"Commit"}},
          {"subject":{"title":"A release","url":"https://api.github.com/repos/o/r/releases/9","type":"Release"}},
          {"subject":{"title":"No url","url":null,"type":"CheckSuite"}}]"#;
        let urls: Vec<String> = notifications(body)
            .unwrap()
            .into_iter()
            .map(|e| e.url.to_string())
            .collect();
        assert_eq!(
            urls,
            [
                "https://github.com/o/r/pull/12",
                "https://github.com/o/r/issues/5",
                "https://github.com/o/r/commit/abc123"
            ]
        );
    }
}
