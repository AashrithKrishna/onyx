//! Web search suggestions behind an injectable fetcher, so tests never touch the network.

use crate::url_utils::is_likely_url;
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
#[error("fetch failed: {0}")]
pub struct FetchError(pub String);

pub trait Fetch {
    fn get(&self, url: &str) -> Result<String, FetchError>;
}

/// Blocking ureq fetcher with a short timeout. Not exercised by tests.
pub struct UreqFetch {
    pub timeout: Duration,
}

impl Default for UreqFetch {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(2),
        }
    }
}

impl Fetch for UreqFetch {
    fn get(&self, url: &str) -> Result<String, FetchError> {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(self.timeout))
            .build()
            .into();
        agent
            .get(url)
            .call()
            .map_err(|e| FetchError(e.to_string()))?
            .body_mut()
            .read_to_string()
            .map_err(|e| FetchError(e.to_string()))
    }
}

/// Nook uses Google's endpoint only.
pub fn google_suggest_url(query: &str) -> String {
    crate::engines::fill_template(
        "https://suggestqueries.google.com/complete/search?client=firefox&q={query}",
        query,
    )
}

/// `["query", ["s1", "s2"], ...]` -> the strings, at most `max`. Anything else is empty.
pub fn parse_suggestions(body: &str, max: usize) -> Vec<String> {
    let Ok(serde_json::Value::Array(a)) = serde_json::from_str::<serde_json::Value>(body) else {
        return vec![];
    };
    let Some(serde_json::Value::Array(items)) = a.get(1) else {
        return vec![];
    };
    items
        .iter()
        .filter_map(|v| v.as_str())
        .take(max)
        .map(str::to_string)
        .collect()
}

/// Empty on error, on blank input, and for URL-like input: a complete URL must not be sent to a
/// remote suggestion provider. The caller must not call this for a private tab's typing either.
pub fn suggestions(f: &dyn Fetch, query: &str, max: usize) -> Vec<String> {
    let q = query.trim();
    if q.is_empty() || is_likely_url(q) {
        return vec![];
    }
    f.get(&google_suggest_url(q))
        .map(|b| parse_suggestions(&b, max))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Canned(Result<String, String>, RefCell<Vec<String>>);
    impl Fetch for Canned {
        fn get(&self, url: &str) -> Result<String, FetchError> {
            self.1.borrow_mut().push(url.to_string());
            self.0.clone().map_err(FetchError)
        }
    }
    fn canned(b: &str) -> Canned {
        Canned(Ok(b.into()), RefCell::new(vec![]))
    }

    #[test]
    fn url_like_query_is_not_fetched() {
        let f = canned("[]");
        for q in [
            "https://secret.test/path?token=abc",
            "example.test/a",
            "localhost:3000",
            "  ",
        ] {
            assert!(suggestions(&f, q, 5).is_empty());
        }
        assert!(f.1.borrow().is_empty());
    }

    #[test]
    fn parses_google_array_shape() {
        let f = canned(r#"["rust",["rust lang","rust book","rustup"],[],{}]"#);
        assert_eq!(
            suggestions(&f, "rust", 5),
            ["rust lang", "rust book", "rustup"]
        );
    }

    #[test]
    fn max_respected() {
        let f = canned(r#"["r",["a","b","c"]]"#);
        assert_eq!(suggestions(&f, "r", 2), ["a", "b"]);
    }

    #[test]
    fn bad_json_and_wrong_shapes_are_empty() {
        for b in [
            "",
            "not json",
            "{}",
            "[]",
            r#"["q", "notarray"]"#,
            r#"["q",[1,2,null]]"#,
        ] {
            assert!(parse_suggestions(b, 5).is_empty(), "{b}");
        }
    }

    #[test]
    fn fetch_error_is_empty() {
        let f = Canned(Err("offline".into()), RefCell::new(vec![]));
        assert!(suggestions(&f, "rust", 5).is_empty());
    }

    #[test]
    fn query_is_encoded() {
        let f = canned("[]");
        suggestions(&f, "a b&c", 5);
        assert!(f.1.borrow()[0].ends_with("&q=a%20b%26c"));
    }
}
