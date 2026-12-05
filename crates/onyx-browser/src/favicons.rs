//! Favicons: the per-site cache key, which `<link rel=icon>` to fetch, a bounded LRU of decoded
//! icons and the download. Ported from Nook's `FaviconCache` (key, max age).

use std::collections::HashMap;
use std::io::Read;
use std::time::Duration;

use serde::Deserialize;
use url::Url;

/// How long a stored favicon is trusted before a visit fetches it again (Nook's `maxAge`).
pub const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// Decoded icons kept in memory.
pub const LRU_CAP: usize = 256;
/// Stored size: 32 pt at 2x.
pub const PIXELS: u32 = 64;
const MAX_BYTES: u64 = 512 * 1024;

/// The host, plus `_port` when the port is not the scheme's default (Nook's `key(for:)`).
pub fn key(url: &Url) -> Option<String> {
    let host = url
        .host_str()
        .filter(|h| !h.is_empty())?
        .to_ascii_lowercase();
    match url.port() {
        Some(p) => Some(format!("{host}_{p}")),
        None => Some(host),
    }
}

/// One `<link rel="…icon…">` from a page, as the page script reports it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct IconLink {
    pub href: String,
    #[serde(default)]
    pub rel: String,
    #[serde(default)]
    pub sizes: Option<String>,
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
}

impl IconLink {
    fn is_svg(&self) -> bool {
        self.kind.as_deref().is_some_and(|t| t.contains("svg"))
            || self
                .href
                .to_ascii_lowercase()
                .split(['?', '#'])
                .next()
                .is_some_and(|p| p.ends_with(".svg"))
    }

    /// The largest declared edge, if any ("any" counts as unknown).
    fn size(&self) -> Option<u32> {
        self.sizes
            .as_deref()?
            .split_whitespace()
            .filter_map(|s| s.split_once(['x', 'X'])?.0.parse().ok())
            .max()
    }
}

/// The icon to fetch: the non-SVG link whose size is closest to `PIXELS` (unsized links count
/// as 32), else `/favicon.ico` on the page's origin.
pub fn pick(links: &[IconLink], page: &Url) -> Option<Url> {
    let best = links
        .iter()
        .filter(|l| l.rel.to_ascii_lowercase().contains("icon") && !l.is_svg())
        .filter_map(|l| Some((page.join(&l.href).ok()?, l.size().unwrap_or(32))))
        .filter(|(u, _)| matches!(u.scheme(), "http" | "https"))
        .min_by_key(|(_, size)| size.abs_diff(PIXELS));
    best.map(|(u, _)| u)
        .or_else(|| page.join("/favicon.ico").ok())
        .filter(|u| matches!(u.scheme(), "http" | "https"))
}

/// A small least-recently-used map.
pub struct Lru<V> {
    cap: usize,
    tick: u64,
    map: HashMap<String, (u64, V)>,
}

impl<V: Clone> Lru<V> {
    pub fn new(cap: usize) -> Self {
        Lru {
            cap,
            tick: 0,
            map: HashMap::new(),
        }
    }

    pub fn get(&mut self, key: &str) -> Option<V> {
        self.tick += 1;
        let tick = self.tick;
        self.map.get_mut(key).map(|e| {
            e.0 = tick;
            e.1.clone()
        })
    }

    pub fn put(&mut self, key: String, value: V) {
        self.tick += 1;
        self.map.insert(key, (self.tick, value));
        if self.map.len() > self.cap {
            // shortcut: O(n) eviction; fine at 256 entries.
            if let Some(oldest) = self
                .map
                .iter()
                .min_by_key(|(_, e)| e.0)
                .map(|(k, _)| k.clone())
            {
                self.map.remove(&oldest);
            }
        }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

/// True for a host that is this Mac or the local network: loopback, link-local, private-LAN
/// and unique-local addresses, `localhost` and `.local` names. A page must not make Onyx
/// request those. shortcut: names are not resolved, so a public name that points at a private
/// address passes; resolve and check the address if that matters.
pub fn is_local_host(url: &Url) -> bool {
    use std::net::{Ipv4Addr, Ipv6Addr};
    let private4 = |a: Ipv4Addr| {
        a.is_loopback()
            || a.is_private()
            || a.is_link_local()
            || a.is_unspecified()
            || a.octets()[0] == 100 && a.octets()[1] & 0xc0 == 64 // 100.64.0.0/10, carrier-grade NAT
    };
    match url.host() {
        None => true,
        Some(url::Host::Ipv4(a)) => private4(a),
        Some(url::Host::Ipv6(a)) => {
            let seg = a.segments();
            a.is_loopback()
                || a.is_unspecified()
                || seg[0] & 0xfe00 == 0xfc00 // unique local
                || seg[0] & 0xffc0 == 0xfe80 // link-local
                || a.to_ipv4_mapped().is_some_and(private4)
                || a == Ipv6Addr::LOCALHOST
        }
        Some(url::Host::Domain(d)) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            d == "localhost"
                || d.ends_with(".localhost")
                || d.ends_with(".local")
                || !d.contains('.')
        }
    }
}

/// Downloads an icon: public http(s) hosts only (redirects included), 10 s, at most 512 KB.
pub fn fetch(url: &Url) -> Result<Vec<u8>, String> {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .build();
    // Redirects are followed here, so each hop is checked too.
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .tls_config(tls)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .build()
        .into();
    let mut url = url.clone();
    let mut hops = 0;
    let response = loop {
        if !matches!(url.scheme(), "http" | "https") {
            return Err(format!("not fetching a {} icon", url.scheme()));
        }
        if is_local_host(&url) {
            return Err("not fetching an icon from this Mac or the local network".into());
        }
        let response = agent.get(url.as_str()).call().map_err(|e| e.to_string())?;
        let status = response.status().as_u16();
        if (300..400).contains(&status) {
            hops += 1;
            let next = response
                .headers()
                .get("location")
                .and_then(|l| l.to_str().ok())
                .and_then(|l| url.join(l).ok());
            match next {
                Some(next) if hops <= 5 => url = next,
                _ => return Err("too many redirects".into()),
            }
            continue;
        }
        if !(200..300).contains(&status) {
            return Err(format!("icon request failed with status {status}"));
        }
        break response;
    };
    let mut bytes = Vec::new();
    response
        .into_body()
        .into_reader()
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("icon too large".into());
    }
    if bytes.is_empty() {
        return Err("empty icon".into());
    }
    Ok(bytes)
}

/// The `<link>` tags of an HTML head that name an icon (`rel` containing "icon", which covers
/// `apple-touch-icon`) or a web app manifest, as (rel, href, sizes). Reads only the first 256 KB.
pub fn links_in_html(html: &str) -> Vec<IconLink> {
    let mut end = html.len().min(256 * 1024);
    while !html.is_char_boundary(end) {
        end -= 1;
    }
    let html = &html[..end];
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = lower[at..].find("<link") {
        let start = at + i + 5;
        let Some(len) = lower[start..].find('>') else {
            break;
        };
        at = start + len;
        let tag = &html[start..at];
        let attr = |name: &str| attribute(tag, name);
        let (Some(rel), Some(href)) = (attr("rel"), attr("href")) else {
            continue;
        };
        let rel_l = rel.to_ascii_lowercase();
        if rel_l.contains("icon") || rel_l.contains("manifest") {
            out.push(IconLink {
                href,
                rel: rel_l,
                sizes: attr("sizes"),
                kind: attr("type"),
            });
        }
    }
    out
}

/// The value of attribute `name` in the text of one tag (quoted or bare).
fn attribute(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(name) {
        let s = from + i;
        from = s + name.len();
        let before_ok = s == 0 || lower.as_bytes()[s - 1].is_ascii_whitespace();
        let rest = tag[from..].trim_start();
        let Some(rest) = rest.strip_prefix('=').filter(|_| before_ok) else {
            continue;
        };
        let rest = rest.trim_start();
        return Some(match rest.chars().next()? {
            q @ ('"' | '\'') => rest[1..].split(q).next()?.to_string(),
            _ => rest
                .split(|c: char| c.is_whitespace() || c == '>')
                .next()?
                .to_string(),
        });
    }
    None
}

/// The icons a web app manifest lists, as links.
pub fn links_in_manifest(json: &str) -> Vec<IconLink> {
    #[derive(Deserialize)]
    struct Manifest {
        #[serde(default)]
        icons: Vec<Entry>,
    }
    #[derive(Deserialize)]
    struct Entry {
        src: String,
        #[serde(default)]
        sizes: Option<String>,
        #[serde(default, rename = "type")]
        kind: Option<String>,
    }
    serde_json::from_str::<Manifest>(json)
        .map(|m| {
            m.icons
                .into_iter()
                .map(|e| IconLink {
                    href: e.src,
                    rel: "icon".into(),
                    sizes: e.sizes,
                    kind: e.kind,
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Gets a site's icon with no third-party lookup, trying in order: the icon the page links
/// to (when `links` has one), `/favicon.ico`, `/apple-touch-icon.png`, then the icons the
/// site's home page and web app manifest declare. `decode` turns bytes into the stored image
/// (None for something that is not a usable picture).
pub fn fetch_icon(
    page: &Url,
    links: &[IconLink],
    decode: &dyn Fn(&[u8]) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    let try_url = |u: &Url| fetch(u).ok().and_then(|b| decode(&b));
    let mut tried: Vec<Url> = Vec::new();
    let mut attempt = |u: Url| -> Option<Vec<u8>> {
        if tried.contains(&u) || tried.len() >= 8 {
            return None;
        }
        tried.push(u.clone());
        try_url(&u)
    };
    if !links.is_empty()
        && let Some(found) = pick(links, page).and_then(&mut attempt)
    {
        return Some(found);
    }
    for path in ["/favicon.ico", "/apple-touch-icon.png"] {
        if let Some(found) = page.join(path).ok().and_then(&mut attempt) {
            return Some(found);
        }
    }
    // The home page: its icon links, then its manifest's.
    let home = page.join("/").ok()?;
    let html = String::from_utf8_lossy(&fetch(&home).ok()?).into_owned();
    let mut declared = links_in_html(&html);
    if let Some(found) = pick(&declared, &home).and_then(&mut attempt) {
        return Some(found);
    }
    let manifest = declared.iter().position(|l| l.rel.contains("manifest"))?;
    let manifest_url = home.join(&declared.swap_remove(manifest).href).ok()?;
    let json = String::from_utf8_lossy(&fetch(&manifest_url).ok()?).into_owned();
    let icons = links_in_manifest(&json);
    let icons: Vec<IconLink> = icons
        .into_iter()
        .filter_map(|mut l| {
            l.href = manifest_url.join(&l.href).ok()?.to_string();
            Some(l)
        })
        .collect();
    pick(&icons, &manifest_url).and_then(attempt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_in_html_cuts_on_a_char_boundary() {
        // A 3-byte character straddles byte 262144: the cut must back up, not panic.
        let link = r#"<link rel="icon" href="/a.png">"#;
        let mut html = String::from(link);
        html.push_str(&"x".repeat(256 * 1024 - link.len() - 1));
        html.push('\u{FFFD}');
        html.push_str(r#"<link rel="icon" href="/late.png">"#);
        assert!(!html.is_char_boundary(256 * 1024));
        let links = links_in_html(&html);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].href, "/a.png");
    }

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    fn link(href: &str, sizes: Option<&str>, kind: Option<&str>) -> IconLink {
        IconLink {
            href: href.into(),
            rel: "icon".into(),
            sizes: sizes.map(Into::into),
            kind: kind.map(Into::into),
        }
    }

    #[test]
    fn key_adds_non_default_port() {
        assert_eq!(
            key(&url("https://Example.com/a")).as_deref(),
            Some("example.com")
        );
        assert_eq!(
            key(&url("https://example.com:443/")).as_deref(),
            Some("example.com")
        );
        assert_eq!(
            key(&url("http://example.com:8080/")).as_deref(),
            Some("example.com_8080")
        );
        assert_eq!(key(&url("about:blank")), None);
    }

    #[test]
    fn pick_prefers_closest_to_64_and_skips_svg() {
        let page = url("https://example.com/a/b");
        let links = [
            link("/16.png", Some("16x16"), None),
            link("icon.svg", None, Some("image/svg+xml")),
            link("/logo.svg?v=2", Some("any"), None),
            link("/180.png", Some("180x180"), None),
            link("/57.png", Some("57x57 32x32"), None),
        ];
        assert_eq!(pick(&links, &page), Some(url("https://example.com/57.png")));
    }

    #[test]
    fn pick_falls_back_to_favicon_ico() {
        let page = url("https://example.com/a/b?q=1");
        assert_eq!(
            pick(&[], &page),
            Some(url("https://example.com/favicon.ico"))
        );
        let only_svg = [link("/i.svg", None, None)];
        assert_eq!(
            pick(&only_svg, &page),
            Some(url("https://example.com/favicon.ico"))
        );
        assert_eq!(pick(&[], &url("about:blank")), None);
    }

    #[test]
    fn pick_ignores_non_http_hrefs() {
        let page = url("https://example.com/");
        let links = [link("data:image/png;base64,AAAA", Some("64x64"), None)];
        assert_eq!(
            pick(&links, &page),
            Some(url("https://example.com/favicon.ico"))
        );
    }

    #[test]
    fn lru_evicts_least_recent_at_cap() {
        let mut lru = Lru::new(2);
        lru.put("a".into(), 1);
        lru.put("b".into(), 2);
        assert_eq!(lru.get("a"), Some(1));
        lru.put("c".into(), 3);
        assert_eq!(lru.len(), 2);
        assert_eq!(lru.get("b"), None);
        assert_eq!(lru.get("a"), Some(1));
        assert_eq!(lru.get("c"), Some(3));
    }

    #[test]
    fn fetch_refuses_non_http() {
        assert!(fetch(&url("file:///etc/passwd")).is_err());
    }

    #[test]
    fn local_and_private_hosts_are_never_fetched() {
        for u in [
            "http://127.0.0.1/favicon.ico",
            "https://localhost/a.png",
            "http://10.0.0.5/a.png",
            "http://192.168.1.1/a.png",
            "http://172.16.0.1/a.png",
            "http://169.254.169.254/latest",
            "http://100.64.0.1/a.png",
            "http://[::1]/a.png",
            "http://[fe80::1]/a.png",
            "http://[fd00::1]/a.png",
            "http://[::ffff:10.0.0.1]/a.png",
            "http://printer.local/a.png",
            "http://nas/a.png",
            "http://foo.localhost/a.png",
        ] {
            assert!(is_local_host(&url(u)), "{u}");
            assert!(fetch(&url(u)).is_err(), "{u}");
        }
        for u in [
            "https://example.com/a.png",
            "http://8.8.8.8/a.png",
            "http://172.32.0.1/a.png",
        ] {
            assert!(!is_local_host(&url(u)), "{u}");
        }
    }

    #[test]
    fn html_links_cover_icons_touch_icons_and_manifest() {
        let html = r#"<head><LINK rel="stylesheet" href="a.css"><link rel='apple-touch-icon' sizes=180x180 href=/t.png>
            <link href="/m.json" rel="manifest"><link rel="shortcut icon" href="/f.ico"></head>"#;
        let l = links_in_html(html);
        assert_eq!(l.len(), 3);
        assert_eq!(l[0].href, "/t.png");
        assert_eq!(l[0].sizes.as_deref(), Some("180x180"));
        assert_eq!(l[1].rel, "manifest");
        assert_eq!(l[2].href, "/f.ico");
    }

    #[test]
    fn manifest_icons_are_links() {
        let l = links_in_manifest(r#"{"icons":[{"src":"i/192.png","sizes":"192x192"}]}"#);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].href, "i/192.png");
        assert!(links_in_manifest("nope").is_empty());
    }
}
