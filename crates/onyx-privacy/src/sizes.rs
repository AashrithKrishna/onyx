//! Real sizes and the per-site grouping behind the cookie and cache views.

use std::collections::{BTreeMap, BTreeSet};

use crate::clear::DataKind;

/// What WebKit reports for one website-data record. `bytes: None` means it did not say.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataRecordFacts {
    /// The record's display name (a host).
    pub name: String,
    pub kinds: BTreeSet<DataKind>,
    pub bytes: Option<u64>,
    pub cookies: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SiteUsage {
    pub host: String,
    pub cookies: usize,
    /// The sum of the sizes WebKit reported; `None` only when none were reported.
    pub bytes: Option<u64>,
    /// Some record of this site had no reported size, so `bytes` is a lower bound.
    pub partial: bool,
    pub kinds: BTreeSet<DataKind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Name,
    Size,
    Cookies,
}

/// "Unknown", "999 bytes", "1.2 KB" (base 1000, one decimal from 1 KB up).
pub fn human(bytes: Option<u64>) -> String {
    let Some(b) = bytes else {
        return "Unknown".to_owned();
    };
    if b < 1000 {
        return if b == 1 {
            "1 byte".into()
        } else {
            format!("{b} bytes")
        };
    }
    let mut v = b as f64 / 1000.0;
    for unit in ["KB", "MB", "GB"] {
        if v < 1000.0 || unit == "GB" {
            return format!("{v:.1} {unit}");
        }
        v /= 1000.0;
    }
    unreachable!()
}

// shortcut: a short second-level list instead of the full public suffix list; extend when a
// real site groups wrongly.
const SECOND_LEVEL: [&str; 8] = ["co", "com", "org", "net", "gov", "edu", "ac", "ne"];

/// The site a host belongs to: its last two labels, three under a `co.uk`-style suffix.
pub fn registrable(host: &str) -> String {
    let host = host.trim_start_matches('.').to_ascii_lowercase();
    let labels: Vec<&str> = host.split('.').collect();
    let n = labels.len();
    if n <= 2 || host.parse::<std::net::IpAddr>().is_ok() {
        return host;
    }
    let take = if labels[n - 1].len() == 2 && SECOND_LEVEL.contains(&labels[n - 2]) {
        3
    } else {
        2
    };
    labels[n.saturating_sub(take)..].join(".")
}

pub fn group_by_site(records: &[DataRecordFacts]) -> Vec<SiteUsage> {
    let mut map: BTreeMap<String, SiteUsage> = BTreeMap::new();
    for r in records {
        let host = registrable(&r.name);
        let u = map.entry(host.clone()).or_insert_with(|| SiteUsage {
            host,
            cookies: 0,
            bytes: None,
            partial: false,
            kinds: BTreeSet::new(),
        });
        u.cookies += r.cookies;
        u.kinds.extend(r.kinds.iter().copied());
        match r.bytes {
            Some(b) => u.bytes = Some(u.bytes.unwrap_or(0) + b),
            None => u.partial = true,
        }
    }
    // A site with some sizes and some unknowns is partial; all unknown stays `None`.
    map.into_values()
        .map(|mut u| {
            if u.bytes.is_none() {
                u.partial = false;
            }
            u
        })
        .collect()
}

/// Sorted by `sort`; sizes largest first when descending, unknown sizes always last.
pub fn sorted(mut v: Vec<SiteUsage>, sort: Sort, asc: bool) -> Vec<SiteUsage> {
    match sort {
        Sort::Name => {
            v.sort_by(|a, b| a.host.cmp(&b.host));
            if !asc {
                v.reverse();
            }
        }
        Sort::Cookies => {
            v.sort_by(|a, b| a.cookies.cmp(&b.cookies).then_with(|| a.host.cmp(&b.host)));
            if !asc {
                v.reverse();
            }
        }
        Sort::Size => {
            let (mut known, unknown): (Vec<_>, Vec<_>) =
                v.into_iter().partition(|u| u.bytes.is_some());
            known.sort_by(|a, b| a.bytes.cmp(&b.bytes).then_with(|| a.host.cmp(&b.host)));
            if !asc {
                known.reverse();
            }
            known.extend(unknown);
            return known;
        }
    }
    v
}

pub fn search(v: &[SiteUsage], q: &str) -> Vec<SiteUsage> {
    let q = q.trim().to_ascii_lowercase();
    v.iter().filter(|u| u.host.contains(&q)).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(name: &str, bytes: Option<u64>, cookies: usize) -> DataRecordFacts {
        DataRecordFacts {
            name: name.into(),
            kinds: BTreeSet::from([DataKind::Cookies]),
            bytes,
            cookies,
        }
    }

    #[test]
    fn human_sizes_and_unknown() {
        assert_eq!(human(None), "Unknown");
        assert_eq!(human(Some(999)), "999 bytes");
        assert_eq!(human(Some(1_234_000)), "1.2 MB");
        assert_eq!(human(Some(1000)), "1.0 KB");
        assert_eq!(human(Some(0)), "0 bytes");
    }

    #[test]
    fn group_by_site_merges_subdomains_and_sums_known_sizes() {
        let g = group_by_site(&[
            rec("a.example.com", Some(100), 2),
            rec("example.com", None, 1),
            rec("other.co.uk", None, 1),
            rec("www.other.co.uk", None, 0),
        ]);
        let e = g.iter().find(|u| u.host == "example.com").unwrap();
        assert_eq!((e.bytes, e.partial, e.cookies), (Some(100), true, 3));
        let o = g.iter().find(|u| u.host == "other.co.uk").unwrap();
        assert_eq!((o.bytes, o.partial), (None, false));
    }

    #[test]
    fn sort_puts_unknown_sizes_last() {
        let g = group_by_site(&[
            rec("a.test", None, 0),
            rec("b.test", Some(5), 0),
            rec("c.test", Some(9), 0),
        ]);
        for asc in [true, false] {
            let s = sorted(g.clone(), Sort::Size, asc);
            assert_eq!(s.last().unwrap().host, "a.test");
        }
        assert_eq!(sorted(g, Sort::Size, false)[0].host, "c.test");
    }

    #[test]
    fn search_matches_host_substring() {
        let g = group_by_site(&[rec("mail.example.com", None, 0), rec("news.test", None, 0)]);
        assert_eq!(search(&g, "EXAM").len(), 1);
        assert_eq!(search(&g, "").len(), 2);
    }

    #[test]
    fn registrable_handles_ips_and_short_hosts() {
        assert_eq!(registrable("127.0.0.1"), "127.0.0.1");
        assert_eq!(registrable("localhost"), "localhost");
        assert_eq!(registrable("a.b.example.com"), "example.com");
        assert_eq!(registrable(".x.bbc.co.uk"), "bbc.co.uk");
    }
}
