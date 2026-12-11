//! Duplicate tabs: two tabs of one profile showing the same page.
//! Pure policy: the app feeds it each tab's address, profile, use time and whether it is awake.

use std::collections::HashMap;

use url::Url;
use uuid::Uuid;

/// Query parameters that only track the visit.
fn is_tracking(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n.starts_with("utm_")
        || matches!(
            n.as_str(),
            "fbclid"
                | "gclid"
                | "dclid"
                | "msclkid"
                | "mc_eid"
                | "mc_cid"
                | "igshid"
                | "_ga"
                | "yclid"
        )
}

/// The address two tabs must share to count as the same page: no plain anchor, no tracking
/// parameters, no trailing slash on the path, host in lower case.
pub fn normalize(url: &Url) -> String {
    let mut u = url.clone();
    // A fragment that routes (#/inbox, #!/page) is part of the page; a plain anchor is not.
    if !u
        .fragment()
        .is_some_and(|f| f.contains('/') || f.starts_with('!'))
    {
        u.set_fragment(None);
    }
    let keep: Vec<(String, String)> = u
        .query_pairs()
        .filter(|(k, _)| !is_tracking(k))
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    if keep.is_empty() {
        u.set_query(None);
    } else {
        u.query_pairs_mut().clear().extend_pairs(keep);
    }
    let path = u.path().trim_end_matches('/').to_owned();
    u.set_path(&path);
    let mut s = u.to_string();
    if path.is_empty() && u.query().is_none() {
        s = s.trim_end_matches('/').to_owned(); // "https://a.com/" and "https://a.com"
    }
    s
}

#[derive(Clone, Copy, Debug)]
pub struct Entry {
    pub id: Uuid,
    /// Tabs share a group only inside one profile (data store).
    pub store: Uuid,
    /// When the user last used it (larger is later).
    pub last_used: f64,
    /// Has a live page (or is on screen).
    pub awake: bool,
    pub visible: bool,
}

/// Groups of two or more tabs showing the same page, each with the id of the one to keep
/// (the visible one, else the most recently used, else the smallest id) first.
pub fn groups(tabs: &[(Entry, Url)]) -> Vec<Vec<Entry>> {
    let mut by: HashMap<(Uuid, String), Vec<Entry>> = HashMap::new();
    for (e, u) in tabs {
        by.entry((e.store, normalize(u))).or_default().push(*e);
    }
    let mut out: Vec<Vec<Entry>> = by.into_values().filter(|g| g.len() > 1).collect();
    for g in &mut out {
        g.sort_by(|a, b| {
            b.visible
                .cmp(&a.visible)
                .then(b.last_used.total_cmp(&a.last_used))
                .then(a.id.cmp(&b.id))
        });
    }
    out.sort_by_key(|g| g[0].id);
    out
}

/// Tabs that are hidden copies of a page awake elsewhere: they sleep first.
pub fn sleep_first(groups: &[Vec<Entry>]) -> Vec<Uuid> {
    let mut v = Vec::new();
    for g in groups {
        // the awake copy that stays: the first awake one (visible, else most recently used)
        let Some(keep) = g.iter().find(|e| e.awake || e.visible) else {
            continue;
        };
        v.extend(
            g.iter()
                .filter(|e| e.id != keep.id && !e.visible)
                .map(|e| e.id),
        );
    }
    v
}

/// Tabs "Close duplicate tabs" closes: every copy but the kept one that is not on screen.
pub fn closable(groups: &[Vec<Entry>]) -> Vec<Uuid> {
    groups
        .iter()
        .flat_map(|g| g.iter().skip(1).filter(|e| !e.visible).map(|e| e.id))
        .collect()
}

/// The open tab of profile `store` already showing `url`, if any: the visible one, else an awake
/// one, else the one used last. Only web pages count.
pub fn existing(tabs: &[(Entry, Url)], store: Uuid, url: &Url) -> Option<Uuid> {
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let want = normalize(url);
    tabs.iter()
        .filter(|(e, u)| e.store == store && normalize(u) == want)
        .map(|(e, _)| e)
        .max_by(|a, b| {
            (a.visible, a.awake)
                .cmp(&(b.visible, b.awake))
                .then(a.last_used.total_cmp(&b.last_used))
                .then(b.id.cmp(&a.id))
        })
        .map(|e| e.id)
}

/// The page address without scheme or `www.`, for comparing what was typed.
fn typed_key(url: &Url) -> String {
    let n = normalize(url);
    let rest = n.split_once("://").map_or(n.as_str(), |(_, r)| r);
    rest.strip_prefix("www.").unwrap_or(rest).to_owned()
}

/// Whether the text typed in the command bar names exactly the page at `address` (a tab's
/// address): the same page, with or without the scheme, `www.`, fragment or tracking parameters.
pub fn typed_names(typed: &str, address: &str) -> bool {
    let typed = typed.trim();
    if typed.is_empty() || typed.contains(char::is_whitespace) {
        return false;
    }
    let parsed = if typed.contains("://") {
        Url::parse(typed)
    } else if typed.contains('.') {
        Url::parse(&format!("https://{typed}"))
    } else {
        return false;
    };
    match (parsed, Url::parse(address)) {
        (Ok(t), Ok(a)) => {
            matches!(t.scheme(), "http" | "https") && t.has_host() && typed_key(&t) == typed_key(&a)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }
    fn e(n: u128, store: u128, last: f64, awake: bool, visible: bool) -> (Entry, Url) {
        (
            Entry {
                id: Uuid::from_u128(n),
                store: Uuid::from_u128(store),
                last_used: last,
                awake,
                visible,
            },
            u("https://example.com/a?x=1&utm_source=n#top"),
        )
    }

    #[test]
    fn normalization_drops_fragment_tracking_and_trailing_slash() {
        let a = normalize(&u("https://Example.com/a/?x=1&utm_source=n&fbclid=z#top"));
        assert_eq!(a, normalize(&u("https://example.com/a?x=1")));
        assert_ne!(a, normalize(&u("https://example.com/a?x=2")));
        assert_eq!(
            normalize(&u("https://a.com/")),
            normalize(&u("https://a.com"))
        );
        assert_eq!(
            normalize(&u("https://a.com/?utm_medium=x")),
            normalize(&u("https://a.com/"))
        );
    }

    #[test]
    fn route_fragments_keep_pages_apart_but_plain_anchors_do_not() {
        let n = |s: &str| normalize(&u(s));
        assert_ne!(n("https://app.test/#/inbox"), n("https://app.test/#/sent"));
        assert_ne!(n("https://app.test/#!/a"), n("https://app.test/#!/b"));
        assert_eq!(n("https://app.test/#/inbox"), n("https://app.test/#/inbox"));
        assert_eq!(n("https://a.test/p#intro"), n("https://a.test/p#usage"));
        assert_eq!(n("https://a.test/p#intro"), n("https://a.test/p"));
    }

    #[test]
    fn groups_stay_inside_a_profile_and_keep_the_visible_then_latest() {
        let t = vec![
            e(1, 7, 5.0, false, false),
            e(2, 7, 9.0, true, false),
            e(3, 8, 1.0, true, false),
        ];
        let g = groups(&t);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0][0].id, Uuid::from_u128(2));
        assert_eq!(closable(&g), vec![Uuid::from_u128(1)]);
        let t = vec![e(1, 7, 5.0, true, true), e(2, 7, 9.0, true, false)];
        let g = groups(&t);
        assert_eq!(g[0][0].id, Uuid::from_u128(1)); // visible wins over later use
        assert_eq!(closable(&g), vec![Uuid::from_u128(2)]);
    }

    #[test]
    fn hidden_copies_of_an_awake_page_sleep_first() {
        let t = vec![
            e(1, 7, 5.0, false, false),
            e(2, 7, 9.0, true, false),
            e(3, 7, 1.0, true, false),
        ];
        let g = groups(&t);
        assert_eq!(
            sleep_first(&g),
            vec![Uuid::from_u128(1), Uuid::from_u128(3)]
        );
        let t = vec![e(1, 7, 5.0, false, false), e(2, 7, 9.0, false, false)];
        assert!(sleep_first(&groups(&t)).is_empty()); // none awake: nothing to share
    }

    #[test]
    fn an_already_open_page_is_found_in_its_own_profile() {
        let t = vec![
            e(1, 7, 5.0, false, false),
            e(2, 7, 9.0, true, false),
            e(3, 8, 99.0, true, true),
        ];
        let page = u("https://example.com/a?x=1&utm_source=z");
        assert_eq!(
            existing(&t, Uuid::from_u128(7), &page),
            Some(Uuid::from_u128(2))
        );
        assert_eq!(
            existing(&t, Uuid::from_u128(8), &page),
            Some(Uuid::from_u128(3))
        );
        assert_eq!(existing(&t, Uuid::from_u128(9), &page), None);
        assert_eq!(
            existing(&t, Uuid::from_u128(7), &u("https://example.com/b")),
            None
        );
        assert_eq!(existing(&t, Uuid::from_u128(7), &u("about:blank")), None);
    }

    #[test]
    fn typed_text_names_a_tab_only_when_it_is_that_exact_page() {
        let a = "https://www.example.com/a/?x=1&utm_source=n#top";
        for typed in [
            "https://example.com/a?x=1",
            "example.com/a?x=1",
            "www.example.com/a?x=1",
            " http://example.com/a?x=1 ",
        ] {
            // the scheme is ignored, as typing a bare address picks one
            assert!(typed_names(typed, a), "{typed}");
        }
        for typed in [
            "example.com/a?x=2",
            "example.com",
            "exam",
            "example.com/a x",
            "",
            "javascript:alert(1)",
            "about:blank",
        ] {
            assert!(!typed_names(typed, a), "{typed}");
        }
    }
}
