//! The Sparkle appcast: plain string building, no XML crate. Newest first, one item per version.
#![allow(dead_code)] // wired up by the release command (task 4)

use crate::version::Version;
use anyhow::{Result, bail};

const MAX_ITEMS: usize = 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub version: Version,
    pub build: u64,
    pub pub_date: String,
    pub min_system: String,
    pub url: String,
    pub length: u64,
    pub ed_signature: String,
    pub notes_link: String,
}

pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

pub fn render(items: &[Item], feed: &str) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <rss version=\"2.0\" xmlns:sparkle=\"http://www.andymatuschak.org/xml-namespaces/sparkle\">\n\
         \x20 <channel>\n",
    );
    out.push_str(&format!(
        "    <title>Onyx</title>\n    <link>{}</link>\n    <description>Onyx updates</description>\n    <language>en</language>\n",
        escape(feed)
    ));
    for i in items {
        out.push_str(&format!(
            "    <item>\n\
             \x20     <title>Version {v}</title>\n\
             \x20     <pubDate>{date}</pubDate>\n\
             \x20     <sparkle:version>{build}</sparkle:version>\n\
             \x20     <sparkle:shortVersionString>{v}</sparkle:shortVersionString>\n\
             \x20     <sparkle:minimumSystemVersion>{min}</sparkle:minimumSystemVersion>\n\
             \x20     <sparkle:releaseNotesLink>{notes}</sparkle:releaseNotesLink>\n\
             \x20     <enclosure url=\"{url}\" sparkle:edSignature=\"{sig}\" length=\"{len}\" type=\"application/octet-stream\"/>\n\
             \x20   </item>\n",
            v = i.version,
            date = escape(&i.pub_date),
            build = i.build,
            min = escape(&i.min_system),
            notes = escape(&i.notes_link),
            url = escape(&i.url),
            sig = escape(&i.ed_signature),
            len = i.length,
        ));
    }
    out.push_str("  </channel>\n</rss>\n");
    out
}

/// Text between `<name>` and `</name>` in `s`.
fn tag<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let start = s.find(&open)? + open.len();
    let end = s[start..].find(&format!("</{name}>"))? + start;
    Some(&s[start..end])
}

fn attr(s: &str, name: &str) -> Option<String> {
    let needle = format!("{name}=\"");
    let start = s.find(&needle)? + needle.len();
    let end = s[start..].find('"')? + start;
    Some(unescape(&s[start..end]))
}

/// Items of an existing appcast; anything that does not parse is dropped, not fatal.
fn parse(xml: &str) -> Vec<Item> {
    xml.split("<item>")
        .skip(1)
        .filter_map(|chunk| {
            let body = chunk.split("</item>").next()?;
            let enclosure = &body[body.find("<enclosure")?..];
            Some(Item {
                version: Version::parse(&unescape(tag(body, "sparkle:shortVersionString")?))
                    .ok()?,
                build: tag(body, "sparkle:version")?.trim().parse().ok()?,
                pub_date: unescape(tag(body, "pubDate")?),
                min_system: unescape(tag(body, "sparkle:minimumSystemVersion")?),
                url: attr(enclosure, "url")?,
                length: attr(enclosure, "length")?.parse().ok()?,
                ed_signature: attr(enclosure, "sparkle:edSignature")?,
                notes_link: unescape(tag(body, "sparkle:releaseNotesLink")?),
            })
        })
        .collect()
}

/// Adds `item` (replacing the same `sparkle:version`), newest first, at most 20 items.
pub fn add_item(existing: Option<&str>, item: Item, feed: &str) -> Result<String> {
    let mut items = existing.map(parse).unwrap_or_default();
    items.retain(|i| i.build != item.build);
    items.push(item);
    items.sort_by_key(|i| std::cmp::Reverse(i.build));
    items.truncate(MAX_ITEMS);
    Ok(render(&items, feed))
}

/// The `sparkle:version` of every item in `xml`.
pub fn builds(xml: &str) -> Vec<u64> {
    parse(xml).iter().map(|i| i.build).collect()
}

/// An Ed25519 signature is 64 bytes: 86 base64 characters plus `==`.
fn is_ed_signature(s: &str) -> bool {
    s.len() == 88
        && s.ends_with("==")
        && s[..86]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
}

pub fn validate_item(item: &Item, owner: &str, repo: &str) -> Result<()> {
    let v = item.version;
    let want = format!("https://github.com/{owner}/{repo}/releases/download/v{v}/Onyx-{v}.zip");
    if item.url != want {
        bail!("enclosure url must be {want}, got {}", item.url);
    }
    if !is_ed_signature(&item.ed_signature) {
        bail!("sparkle:edSignature is not a base64 Ed25519 signature (64 bytes)");
    }
    if item.length == 0 {
        bail!("enclosure length is 0");
    }
    if item.build != v.build_number() {
        bail!(
            "build {} does not match version {v} ({})",
            item.build,
            v.build_number()
        );
    }
    Ok(())
}

/// `(owner, repo, feed url)` for a GitHub remote; the feed is served by GitHub Pages.
pub fn pages_url(remote: &str) -> Result<(String, String, String)> {
    let path = remote
        .strip_prefix("https://github.com/")
        .or_else(|| remote.strip_prefix("git@github.com:"))
        .map(|p| p.trim_end_matches('/').trim_end_matches(".git"));
    let Some((owner, repo)) = path.and_then(|p| p.split_once('/')) else {
        bail!(
            "`{remote}` is not a GitHub remote (https://github.com/o/r.git or git@github.com:o/r.git)"
        );
    };
    if owner.is_empty() || repo.is_empty() || repo.contains('/') {
        bail!("`{remote}` is not a GitHub remote of the form owner/repo");
    }
    let feed = format!(
        "https://{}.github.io/{repo}/appcast.xml",
        owner.to_lowercase()
    );
    Ok((owner.to_string(), repo.to_string(), feed))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIG: &str =
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/ABCDEFGHIJKLMNOPQRSTUV==";

    fn item(v: &str) -> Item {
        let version = Version::parse(v).unwrap();
        Item {
            version,
            build: version.build_number(),
            pub_date: "Sat, 05 Dec 2026 12:00:00 +0000".into(),
            min_system: "15.5".into(),
            url: format!("https://github.com/o/r/releases/download/v{v}/Onyx-{v}.zip"),
            length: 1234,
            ed_signature: SIG.into(),
            notes_link: format!("https://github.com/o/r/releases/tag/v{v}"),
        }
    }

    const FEED: &str = "https://o.github.io/r/appcast.xml";

    #[test]
    fn render_matches_golden() {
        let got = render(&[item("1.0.1"), item("1.0.0")], FEED);
        let item_xml = |v: &str, b: u64| {
            format!(
                "    <item>\n      <title>Version {v}</title>\n      <pubDate>Sat, 05 Dec 2026 12:00:00 +0000</pubDate>\n      <sparkle:version>{b}</sparkle:version>\n      <sparkle:shortVersionString>{v}</sparkle:shortVersionString>\n      <sparkle:minimumSystemVersion>15.5</sparkle:minimumSystemVersion>\n      <sparkle:releaseNotesLink>https://github.com/o/r/releases/tag/v{v}</sparkle:releaseNotesLink>\n      <enclosure url=\"https://github.com/o/r/releases/download/v{v}/Onyx-{v}.zip\" sparkle:edSignature=\"{SIG}\" length=\"1234\" type=\"application/octet-stream\"/>\n    </item>\n"
            )
        };
        let want = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<rss version=\"2.0\" xmlns:sparkle=\"http://www.andymatuschak.org/xml-namespaces/sparkle\">\n  <channel>\n    <title>Onyx</title>\n    <link>{FEED}</link>\n    <description>Onyx updates</description>\n    <language>en</language>\n{}{}  </channel>\n</rss>\n",
            item_xml("1.0.1", 1_000_001),
            item_xml("1.0.0", 1_000_000)
        );
        assert_eq!(got, want);
    }

    #[test]
    fn add_item_replaces_same_version() {
        let first = add_item(None, item("1.0.0"), FEED).unwrap();
        let mut again = item("1.0.0");
        again.length = 999;
        let out = add_item(Some(&first), again, FEED).unwrap();
        assert_eq!(builds(&out), vec![1_000_000]);
        assert!(out.contains("length=\"999\""));
    }

    #[test]
    fn add_item_orders_newest_first_and_keeps_20() {
        let mut xml = None::<String>;
        for p in 0..25 {
            xml = Some(add_item(xml.as_deref(), item(&format!("1.0.{p}")), FEED).unwrap());
        }
        let b = builds(xml.as_deref().unwrap());
        assert_eq!(b.len(), 20);
        assert_eq!(b[0], 1_000_024);
        assert!(b.windows(2).all(|w| w[0] > w[1]));
    }

    #[test]
    fn xml_special_characters_are_escaped() {
        let mut i = item("1.0.0");
        i.notes_link = "https://x/?a=1&b=<2>".into();
        let out = render(&[i.clone()], FEED);
        assert!(out.contains("a=1&amp;b=&lt;2&gt;"));
        assert_eq!(parse(&out)[0].notes_link, i.notes_link);
    }

    #[test]
    fn builds_reads_existing_versions() {
        let xml = render(&[item("1.2.0"), item("1.0.0")], FEED);
        assert_eq!(builds(&xml), vec![1_002_000, 1_000_000]);
        assert!(builds("garbage").is_empty());
    }

    #[test]
    fn validate_rejects_http() {
        let mut i = item("1.0.0");
        i.url = i.url.replace("https", "http");
        assert!(validate_item(&i, "o", "r").is_err());
        assert!(validate_item(&item("1.0.0"), "o", "r").is_ok());
    }

    #[test]
    fn validate_rejects_other_repo() {
        assert!(validate_item(&item("1.0.0"), "o", "other").is_err());
    }

    #[test]
    fn validate_rejects_tag_name_mismatch() {
        let mut i = item("1.0.0");
        i.url = "https://github.com/o/r/releases/download/v1.0.1/Onyx-1.0.0.zip".into();
        assert!(validate_item(&i, "o", "r").is_err());
        let mut i = item("1.0.0");
        i.build = 7;
        assert!(validate_item(&i, "o", "r").is_err());
    }

    #[test]
    fn validate_rejects_short_signature() {
        let mut i = item("1.0.0");
        i.ed_signature = "AAAA".into();
        assert!(validate_item(&i, "o", "r").is_err());
        let mut i = item("1.0.0");
        i.length = 0;
        assert!(validate_item(&i, "o", "r").is_err());
    }

    #[test]
    fn pages_url_from_https_and_ssh_remotes() {
        for r in [
            "https://github.com/AashrithKrishna/onyx.git",
            "git@github.com:AashrithKrishna/onyx.git",
            "https://github.com/AashrithKrishna/onyx",
        ] {
            let (o, repo, feed) = pages_url(r).unwrap();
            assert_eq!((o.as_str(), repo.as_str()), ("AashrithKrishna", "onyx"));
            assert_eq!(feed, "https://aashrithkrishna.github.io/onyx/appcast.xml");
        }
    }

    #[test]
    fn pages_url_rejects_non_github() {
        for r in [
            "https://gitlab.com/o/r.git",
            "http://github.com/o/r",
            "/tmp/repo",
            "https://github.com/o",
        ] {
            assert!(pages_url(r).is_err(), "{r}");
        }
    }
}
