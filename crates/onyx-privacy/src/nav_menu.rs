//! The back and forward long-press menu: which entries, how they read.

use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Back,
    Forward,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NavEntry {
    /// The `go_to` offset from the current page: -1 is the previous page, 1 the next.
    pub index: i32,
    pub title: String,
    pub host: String,
    pub url: Url,
}

pub const TITLE_MAX: usize = 60;

/// `items` is the whole list oldest first and `current` the shown one. Nearest entries first,
/// at most `limit`. A bad `current` or an empty list gives nothing.
pub fn entries(
    items: &[(Url, Option<String>)],
    current: usize,
    direction: Dir,
    limit: usize,
) -> Vec<NavEntry> {
    if current >= items.len() {
        return Vec::new();
    }
    let make = |i: usize, offset: i32| {
        let (url, title) = &items[i];
        let host = url.host_str().unwrap_or_default().to_owned();
        let title = title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .unwrap_or(&host)
            .to_owned();
        NavEntry {
            index: offset,
            title,
            host,
            url: url.clone(),
        }
    };
    match direction {
        Dir::Back => (0..current)
            .rev()
            .take(limit)
            .enumerate()
            .map(|(n, i)| make(i, -(n as i32 + 1)))
            .collect(),
        Dir::Forward => ((current + 1)..items.len())
            .take(limit)
            .enumerate()
            .map(|(n, i)| make(i, n as i32 + 1))
            .collect(),
    }
}

/// The title cut to 60 characters in the middle; a tail equal to the host stays whole.
pub fn display_title(e: &NavEntry) -> String {
    let chars: Vec<char> = e.title.chars().collect();
    if chars.len() <= TITLE_MAX {
        return e.title.clone();
    }
    let host_len = e.host.chars().count();
    let tail = if e.title.ends_with(&e.host) && host_len > 0 {
        host_len.min(40)
    } else {
        20
    };
    let head = TITLE_MAX - 1 - tail;
    let mut s: String = chars[..head].iter().collect();
    s.push('…');
    s.extend(&chars[chars.len() - tail..]);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(n: usize) -> Vec<(Url, Option<String>)> {
        (0..n)
            .map(|i| {
                (
                    Url::parse(&format!("https://h{i}.test/")).unwrap(),
                    Some(format!("Page {i}")),
                )
            })
            .collect()
    }

    #[test]
    fn nearest_first_and_capped_at_limit() {
        let items = list(20);
        let back = entries(&items, 15, Dir::Back, 12);
        assert_eq!(back.len(), 12);
        assert_eq!((back[0].title.as_str(), back[0].index), ("Page 14", -1));
        assert_eq!(back[11].index, -12);
        let fwd = entries(&items, 15, Dir::Forward, 12);
        assert_eq!(fwd.len(), 4);
        assert_eq!((fwd[0].title.as_str(), fwd[0].index), ("Page 16", 1));
    }

    #[test]
    fn empty_title_uses_host() {
        let items = vec![
            (Url::parse("https://a.test/").unwrap(), None),
            (Url::parse("https://b.test/").unwrap(), Some("  ".into())),
            (Url::parse("https://c.test/").unwrap(), None),
        ];
        assert_eq!(entries(&items, 2, Dir::Back, 5)[0].title, "b.test");
    }

    #[test]
    fn empty_list_is_empty() {
        assert!(entries(&[], 0, Dir::Back, 5).is_empty());
        assert!(entries(&list(2), 9, Dir::Forward, 5).is_empty());
        assert!(entries(&list(1), 0, Dir::Back, 5).is_empty());
    }

    #[test]
    fn long_title_elided_keeps_host() {
        let host = "example.com".to_owned();
        let e = NavEntry {
            index: -1,
            title: format!("{} - example.com", "a".repeat(100)),
            host,
            url: Url::parse("https://example.com/").unwrap(),
        };
        let d = display_title(&e);
        assert_eq!(d.chars().count(), TITLE_MAX);
        assert!(d.ends_with("example.com") && d.contains('…'));
        let short = NavEntry {
            title: "Hi".into(),
            ..e
        };
        assert_eq!(display_title(&short), "Hi");
    }
}
