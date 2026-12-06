//! `onyx://` links for Raycast, Alfred and scripts: `open?url=…&reuse=1&space=…`, `search?q=…`
//! and `space?name=…`. Only http(s) pages may be opened, and a link that carries more than it
//! should (an empty or oversized value) is refused whole.
use url::Url;
use uuid::Uuid;

const MAX_LEN: usize = 8192;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// `reuse`: select a tab already on this page instead of opening another.
    Open {
        url: Url,
        reuse: bool,
    },
    Search(String),
    SwitchSpace,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlCommand {
    pub action: Action,
    /// A space name or id as typed; resolve it with [`match_space`].
    pub space: Option<String>,
}

fn clean(v: &str) -> Option<String> {
    let t = v.trim();
    (!t.is_empty() && t.len() <= MAX_LEN).then(|| t.to_owned())
}

/// An http(s) address with a host; nothing else may be opened.
fn web_url(text: &str) -> Option<Url> {
    let url = Url::parse(text).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.host_str().is_some_and(|h| !h.is_empty()))
        .then_some(url)
}

pub fn parse(link: &Url) -> Option<UrlCommand> {
    if !link.scheme().eq_ignore_ascii_case("onyx") {
        return None;
    }
    let mut params = std::collections::HashMap::new();
    for (k, v) in link.query_pairs() {
        params
            .entry(k.into_owned())
            .or_insert_with(|| v.into_owned());
    }
    // A space key that is empty or oversized rejects the command rather than widening it.
    if params.get("space").is_some_and(|s| clean(s).is_none()) {
        return None;
    }
    let take = |k: &str| params.get(k).and_then(|v| clean(v));
    let space = take("space");
    match link.host_str()?.to_ascii_lowercase().as_str() {
        "open" => Some(UrlCommand {
            action: Action::Open {
                url: web_url(&take("url")?)?,
                reuse: take("reuse").as_deref() == Some("1"),
            },
            space,
        }),
        "search" => Some(UrlCommand {
            action: Action::Search(take("q")?),
            space,
        }),
        "space" => Some(UrlCommand {
            action: Action::SwitchSpace,
            space: Some(take("name")?),
        }),
        _ => None,
    }
}

/// The space whose id or name (exact, case-insensitive) is `text`; the first in order.
pub fn match_space(text: &str, spaces: &[(Uuid, String)]) -> Option<Uuid> {
    if let Ok(id) = Uuid::parse_str(text)
        && spaces.iter().any(|(s, _)| *s == id)
    {
        return Some(id);
    }
    spaces
        .iter()
        .find(|(_, n)| n.to_lowercase() == text.to_lowercase())
        .map(|(id, _)| *id)
}

/// The same page: scheme and host ignore case, the fragment and trailing slashes are dropped.
pub fn is_same_page(a: &Url, b: &Url) -> bool {
    fn key(u: &Url) -> String {
        let mut u = u.clone();
        u.set_fragment(None);
        let path = u.path().trim_end_matches('/').to_owned();
        u.set_path(&path);
        u.to_string()
    }
    key(a) == key(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Option<UrlCommand> {
        parse(&Url::parse(s).unwrap())
    }

    #[test]
    fn open_search_and_space_parse() {
        let c =
            p("onyx://open?url=https%3A%2F%2Fexample.com%2Fa%3Fb%3D1&reuse=1&space=Work").unwrap();
        assert_eq!(
            c.action,
            Action::Open {
                url: Url::parse("https://example.com/a?b=1").unwrap(),
                reuse: true
            }
        );
        assert_eq!(c.space.as_deref(), Some("Work"));
        assert_eq!(
            p("onyx://search?q=rust%20lang").unwrap().action,
            Action::Search("rust lang".into())
        );
        let s = p("onyx://space?name=Home").unwrap();
        assert_eq!(
            (s.action, s.space.as_deref()),
            (Action::SwitchSpace, Some("Home"))
        );
    }

    #[test]
    fn anything_else_is_refused() {
        for bad in [
            "onyx://open?url=javascript%3Aalert(1)",
            "onyx://open?url=file%3A%2F%2F%2Fetc%2Fpasswd",
            "onyx://open",
            "onyx://open?url=",
            "onyx://search?q=%20",
            "onyx://space",
            "onyx://open?url=https%3A%2F%2Fa.test&space=",
            "onyx://delete-everything",
        ] {
            assert_eq!(p(bad), None, "{bad}");
        }
        assert_eq!(p(&format!("onyx://search?q={}", "a".repeat(9000))), None);
        assert_eq!(parse(&Url::parse("https://onyx.test/").unwrap()), None);
    }

    #[test]
    fn spaces_match_by_id_or_name() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let s = vec![(a, "Home".to_string()), (b, "Work".to_string())];
        assert_eq!(match_space("work", &s), Some(b));
        assert_eq!(match_space(&a.to_string(), &s), Some(a));
        assert_eq!(match_space("Play", &s), None);
    }

    #[test]
    fn same_page_ignores_fragment_and_trailing_slash() {
        let u = |s: &str| Url::parse(s).unwrap();
        assert!(is_same_page(
            &u("https://A.test/x/#top"),
            &u("https://a.test/x")
        ));
        assert!(!is_same_page(
            &u("https://a.test/x?q=1"),
            &u("https://a.test/x")
        ));
    }
}
