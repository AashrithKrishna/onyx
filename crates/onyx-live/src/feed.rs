//! RSS 2.0 / Atom / RDF reading and Zen's selection rules (time range, item limit).

use std::collections::HashSet;
use std::time::Duration;

use quick_xml::{Reader, events::Event};
use time::{
    OffsetDateTime,
    format_description::well_known::{Rfc2822, Rfc3339},
};
use url::Url;

use crate::source::{LiveEntry, LiveError};

pub(crate) struct FeedItem {
    pub entry: LiveEntry,
    /// Unix seconds, when the item carries a parseable date.
    pub date: Option<i64>,
}

pub(crate) struct Feed {
    pub title: Option<String>,
    pub items: Vec<FeedItem>,
}

fn bad(e: impl std::fmt::Display) -> LiveError {
    LiveError::Failed(format!("not a feed: {e}"))
}

/// Document order. Anything that is not an `rss`, `feed` or `rdf:RDF` document is an error, so an
/// error page never reads as an empty feed.
pub(crate) fn parse(body: &[u8], base: &Url) -> Result<Feed, LiveError> {
    let mut reader = Reader::from_reader(body);
    let mut title: Option<String> = None;
    let mut raw: Vec<(String, String, Option<String>)> = Vec::new(); // link, title, date
    let (mut saw_root, mut in_item, mut in_source) = (false, false, false);
    let mut depth = 0usize;
    let (mut link, mut item_title, mut date): (Option<String>, String, Option<String>) =
        (None, String::new(), None);
    let mut text = String::new();
    let mut buf = Vec::new();

    let take_href = |e: &quick_xml::events::BytesStart, link: &mut Option<String>| {
        let (mut href, mut rel) = (None, None);
        for a in e.attributes().flatten() {
            let v = a
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .map(|v| v.into_owned())
                .ok();
            match a.key.as_ref() {
                "href" => href = v,
                "rel" => rel = v,
                _ => {}
            }
        }
        if link.is_none() && rel.as_deref().unwrap_or("alternate") == "alternate" {
            *link = href;
        }
    };

    loop {
        let event = reader.read_event_into(&mut buf).map_err(bad)?;
        match event {
            Event::Start(ref e) | Event::Empty(ref e) => {
                let name = e.name().as_ref().to_owned();
                if !saw_root {
                    if !matches!(name.as_str(), "rss" | "feed" | "rdf:RDF") {
                        return Err(LiveError::Failed("not a feed".into()));
                    }
                    saw_root = true;
                }
                match name.as_str() {
                    "item" | "entry" => {
                        (in_item, link, item_title, date) = (true, None, String::new(), None)
                    }
                    // Atom's <source> carries the origin feed's own title and links.
                    "source" if in_item && matches!(event, Event::Start(_)) => in_source = true,
                    "link" if in_item && !in_source => take_href(e, &mut link),
                    _ => {}
                }
                if matches!(event, Event::Start(_)) {
                    depth += 1;
                }
                text.clear();
            }
            Event::Text(ref t) => text.push_str(&t.xml10_content()),
            Event::CData(ref c) => text.push_str(&c.xml10_content()),
            Event::GeneralRef(ref r) => {
                if let Ok(Some(c)) = r.resolve_char_ref() {
                    text.push(c);
                } else {
                    match &**r {
                        "lt" => text.push('<'),
                        "gt" => text.push('>'),
                        "amp" => text.push('&'),
                        "quot" => text.push('"'),
                        "apos" => text.push('\''),
                        _ => {}
                    }
                }
            }
            Event::End(ref e) => {
                depth = depth.saturating_sub(1);
                let value = text.trim().to_owned();
                match e.name().as_ref() {
                    "source" => in_source = false,
                    _ if in_source => {}
                    "item" | "entry" => {
                        if let Some(l) = link.take() {
                            raw.push((l, std::mem::take(&mut item_title), date.take()));
                        }
                        in_item = false;
                    }
                    "title" if in_item => item_title = plain(&value),
                    "title" if title.is_none() => {
                        title = Some(plain(&value)).filter(|t| !t.is_empty())
                    }
                    "link" if in_item && link.is_none() && !value.is_empty() => link = Some(value),
                    "pubDate" | "updated" | "published" | "dc:date"
                        if in_item && date.is_none() =>
                    {
                        date = Some(value)
                    }
                    _ => {}
                }
                text.clear();
            }
            // An unfinished document must not read as an empty feed.
            Event::Eof if depth != 0 => return Err(LiveError::Failed("truncated feed".into())),
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    if !saw_root {
        return Err(LiveError::Failed("not a feed".into()));
    }
    let mut seen = HashSet::new();
    let items = raw
        .into_iter()
        .filter_map(|(l, t, d)| {
            let url = base
                .join(l.trim())
                .ok()
                .filter(|u| matches!(u.scheme(), "http" | "https"))?;
            let title = if t.is_empty() { url.to_string() } else { t };
            Some(FeedItem {
                date: d.as_deref().and_then(unix_of),
                entry: LiveEntry { url, title },
            })
        })
        .filter(|i| seen.insert(i.entry.url.clone()))
        .collect();
    Ok(Feed { title, items })
}

/// Zen's rules: with a time range, items older than the cutoff or without a date go; then the first
/// `max_items`. (Zen also drops undated items when the range is all time; Onyx keeps them.)
pub(crate) fn select(
    feed: Vec<FeedItem>,
    now_unix: i64,
    range: Duration,
    max_items: usize,
) -> Vec<LiveEntry> {
    let cutoff = now_unix.saturating_sub(i64::try_from(range.as_secs()).unwrap_or(i64::MAX));
    feed.into_iter()
        .filter(|i| range.is_zero() || i.date.is_some_and(|d| d >= cutoff))
        .map(|i| i.entry)
        .take(max_items)
        .collect()
}

fn unix_of(s: &str) -> Option<i64> {
    let s = s.trim();
    OffsetDateTime::parse(s, &Rfc2822)
        .or_else(|_| OffsetDateTime::parse(s, &Rfc3339))
        .ok()
        .map(OffsetDateTime::unix_timestamp)
}

/// Markup stripped and whitespace collapsed (titles sometimes arrive as HTML in CDATA).
fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://blog.example.com/feed.xml").unwrap()
    }

    const RSS: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>My blog</title>
      <item><title><![CDATA[Hello <b>world</b>]]></title><link>https://blog.example.com/a</link><pubDate>Fri, 04 Dec 2026 10:00:00 GMT</pubDate></item>
      <item><title>Tom &amp; Jerry</title><link>/b</link><pubDate>Mon, 01 Jan 2024 00:00:00 GMT</pubDate></item>
      <item><title>Bad scheme</title><link>javascript:alert(1)</link></item>
      <item><title>No date</title><link>https://blog.example.com/c</link></item>
    </channel></rss>"#;

    const ATOM: &str = r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>Atom blog</title>
      <entry><title>First</title><link rel="self" href="https://x.test/self"/><link href="https://x.test/1"/><updated>2026-12-04T10:00:00Z</updated></entry>
      </feed>"#;

    #[test]
    fn rss_items_in_order_with_cdata_title() {
        let f = parse(RSS.as_bytes(), &base()).unwrap();
        assert_eq!(f.title.as_deref(), Some("My blog"));
        assert_eq!(f.items[0].entry.title, "Hello world");
        assert_eq!(f.items.len(), 3);
    }

    #[test]
    fn entities_decoded_in_titles() {
        assert_eq!(
            parse(RSS.as_bytes(), &base()).unwrap().items[1].entry.title,
            "Tom & Jerry"
        );
    }

    #[test]
    fn feed_relative_links_resolve_against_base() {
        assert_eq!(
            parse(RSS.as_bytes(), &base()).unwrap().items[1]
                .entry
                .url
                .as_str(),
            "https://blog.example.com/b"
        );
    }

    #[test]
    fn non_http_links_dropped() {
        let f = parse(RSS.as_bytes(), &base()).unwrap();
        assert!(f.items.iter().all(|i| i.entry.url.scheme() == "https"));
    }

    #[test]
    fn atom_uses_href_not_text() {
        let f = parse(ATOM.as_bytes(), &base()).unwrap();
        assert_eq!(f.title.as_deref(), Some("Atom blog"));
        assert_eq!(f.items[0].entry.url.as_str(), "https://x.test/1");
        assert_eq!(f.items[0].date, Some(1_796_378_400));
    }

    #[test]
    fn atom_source_metadata_is_ignored() {
        let xml = r#"<feed><title>F</title><entry><source><title>Origin</title><link href="https://o.test/"/></source><title>Post</title><link href="https://x.test/p"/></entry></feed>"#;
        let f = parse(xml.as_bytes(), &base()).unwrap();
        assert_eq!(
            (
                f.items[0].entry.title.as_str(),
                f.items[0].entry.url.as_str()
            ),
            ("Post", "https://x.test/p")
        );
    }

    #[test]
    fn truncated_feed_is_error_but_empty_feed_is_ok() {
        assert!(parse(b"<rss><channel>", &base()).is_err());
        assert!(
            parse(b"<rss><channel></channel></rss>", &base())
                .unwrap()
                .items
                .is_empty()
        );
    }

    #[test]
    fn non_feed_xml_is_error() {
        assert!(parse(b"<html><body>Not found</body></html>", &base()).is_err());
        assert!(parse(b"plain text", &base()).is_err());
    }

    #[test]
    fn time_range_cuts_old_and_zero_means_all() {
        let items = || parse(RSS.as_bytes(), &base()).unwrap().items;
        let now = 1_796_378_400 + 3600; // 2026-12-04 11:00Z
        let day = Duration::from_secs(86_400);
        let titles = |v: Vec<LiveEntry>| v.into_iter().map(|e| e.title).collect::<Vec<_>>();
        assert_eq!(titles(select(items(), now, day, 10)), ["Hello world"]);
        assert_eq!(select(items(), now, Duration::ZERO, 10).len(), 3);
    }

    #[test]
    fn max_items_limits() {
        let items = parse(RSS.as_bytes(), &base()).unwrap().items;
        assert_eq!(select(items, 0, Duration::ZERO, 2).len(), 2);
    }
}
