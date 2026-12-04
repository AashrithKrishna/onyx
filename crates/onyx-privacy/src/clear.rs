//! What "clear" means: scopes, the exact data types each removes, who matches a site, cookie
//! risk and the confirmation text.

use serde::{Deserialize, Serialize};

use crate::sizes::registrable;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CookieScope {
    ThisSite(String),
    Expired,
    All,
    ThirdParty,
    HighRisk,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CacheScope {
    ThisSite(String),
    Stale,
    Disk,
    Memory,
    All,
    PersonalData,
    Favicons,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ClearScope {
    Cookies(CookieScope),
    Cache(CacheScope),
    BrowsingHistory,
    AllWebsiteData,
    PrivacyCleanup,
    CookiesAndRefresh,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum DataKind {
    Cookies,
    DiskCache,
    MemoryCache,
    LocalStorage,
    SessionStorage,
    IndexedDb,
    WebSql,
    ServiceWorkers,
    OfflineAppCache,
    FetchCache,
}

pub const ALL_KINDS: [DataKind; 10] = [
    DataKind::Cookies,
    DataKind::DiskCache,
    DataKind::MemoryCache,
    DataKind::LocalStorage,
    DataKind::SessionStorage,
    DataKind::IndexedDb,
    DataKind::WebSql,
    DataKind::ServiceWorkers,
    DataKind::OfflineAppCache,
    DataKind::FetchCache,
];

/// The website data types a scope removes. History and favicons are not website data.
pub fn kinds(scope: &ClearScope) -> Vec<DataKind> {
    use DataKind::*;
    match scope {
        ClearScope::Cookies(_) | ClearScope::CookiesAndRefresh => vec![Cookies],
        ClearScope::Cache(c) => match c {
            CacheScope::ThisSite(_) | CacheScope::Stale | CacheScope::All => {
                vec![DiskCache, MemoryCache, FetchCache, OfflineAppCache]
            }
            CacheScope::Disk => vec![DiskCache, FetchCache],
            CacheScope::Memory => vec![MemoryCache],
            CacheScope::PersonalData => vec![LocalStorage, SessionStorage, IndexedDb, WebSql],
            CacheScope::Favicons => vec![],
        },
        ClearScope::BrowsingHistory => vec![],
        ClearScope::AllWebsiteData => ALL_KINDS.to_vec(),
        ClearScope::PrivacyCleanup => vec![Cookies, DiskCache, MemoryCache, FetchCache],
    }
}

impl ClearScope {
    /// Stable id for menu actions (`privacy.clear:<id>`). A site scope carries no site here.
    pub fn id(&self) -> &'static str {
        match self {
            ClearScope::Cookies(CookieScope::ThisSite(_)) => "cookies.this_site",
            ClearScope::Cookies(CookieScope::Expired) => "cookies.expired",
            ClearScope::Cookies(CookieScope::All) => "cookies.all",
            ClearScope::Cookies(CookieScope::ThirdParty) => "cookies.third_party",
            ClearScope::Cookies(CookieScope::HighRisk) => "cookies.high_risk",
            ClearScope::Cache(CacheScope::ThisSite(_)) => "cache.this_site",
            ClearScope::Cache(CacheScope::Stale) => "cache.stale",
            ClearScope::Cache(CacheScope::Disk) => "cache.disk",
            ClearScope::Cache(CacheScope::Memory) => "cache.memory",
            ClearScope::Cache(CacheScope::All) => "cache.all",
            ClearScope::Cache(CacheScope::PersonalData) => "cache.personal",
            ClearScope::Cache(CacheScope::Favicons) => "cache.favicons",
            ClearScope::BrowsingHistory => "history",
            ClearScope::AllWebsiteData => "all",
            ClearScope::PrivacyCleanup => "cleanup",
            ClearScope::CookiesAndRefresh => "cookies.refresh",
        }
    }

    /// The scope for an id; the site scopes need `site` (`None` gives `None`).
    pub fn parse(id: &str, site: Option<&str>) -> Option<ClearScope> {
        let site = || site.map(str::to_owned);
        Some(match id {
            "cookies.this_site" => ClearScope::Cookies(CookieScope::ThisSite(site()?)),
            "cookies.expired" => ClearScope::Cookies(CookieScope::Expired),
            "cookies.all" => ClearScope::Cookies(CookieScope::All),
            "cookies.third_party" => ClearScope::Cookies(CookieScope::ThirdParty),
            "cookies.high_risk" => ClearScope::Cookies(CookieScope::HighRisk),
            "cache.this_site" => ClearScope::Cache(CacheScope::ThisSite(site()?)),
            "cache.stale" => ClearScope::Cache(CacheScope::Stale),
            "cache.disk" => ClearScope::Cache(CacheScope::Disk),
            "cache.memory" => ClearScope::Cache(CacheScope::Memory),
            "cache.all" => ClearScope::Cache(CacheScope::All),
            "cache.personal" => ClearScope::Cache(CacheScope::PersonalData),
            "cache.favicons" => ClearScope::Cache(CacheScope::Favicons),
            "history" => ClearScope::BrowsingHistory,
            "all" => ClearScope::AllWebsiteData,
            "cleanup" => ClearScope::PrivacyCleanup,
            "cookies.refresh" => ClearScope::CookiesAndRefresh,
            _ => return None,
        })
    }

    /// The host this scope is limited to, if any.
    pub fn site(&self) -> Option<&str> {
        match self {
            ClearScope::Cookies(CookieScope::ThisSite(s))
            | ClearScope::Cache(CacheScope::ThisSite(s)) => Some(s),
            _ => None,
        }
    }
}

/// Whether a record or cookie domain belongs to `host`: equal, or a subdomain of it. A leading
/// dot on a cookie domain is ignored; `notexample.com` never matches `example.com`.
pub fn site_matches(record_name: &str, host: &str) -> bool {
    let r = record_name.trim_start_matches('.').to_ascii_lowercase();
    let h = host.trim_start_matches('.').to_ascii_lowercase();
    !h.is_empty() && (r == h || r.ends_with(&format!(".{h}")))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SameSite {
    None,
    Lax,
    Strict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CookieRisk {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CookieFacts {
    pub name: String,
    pub domain: String,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: Option<SameSite>,
    pub third_party: bool,
    pub session: bool,
    pub expires: Option<f64>,
    pub size: u64,
}

const TRACKING_NAMES: [&str; 12] = [
    "_ga", "_gid", "_gat", "_fbp", "_fbc", "fr", "ide", "muid", "_uetsid", "_hjid", "__utma",
    "_clck",
];

pub fn risk(c: &CookieFacts) -> CookieRisk {
    let tracker = TRACKING_NAMES.contains(&c.name.to_ascii_lowercase().as_str());
    if (c.third_party && !c.secure) || tracker {
        CookieRisk::High
    } else if c.third_party {
        CookieRisk::Medium
    } else {
        CookieRisk::Low
    }
}

/// A session cookie never expires on its own; a dated one is expired at or after its date.
pub fn is_expired(c: &CookieFacts, now: f64) -> bool {
    !c.session && c.expires.is_some_and(|e| e <= now)
}

pub fn is_third_party(cookie_domain: &str, page_host: &str) -> bool {
    registrable(cookie_domain) != registrable(page_host)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreChoice {
    CurrentProfile,
    EveryProfile,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClearRequest {
    pub scope: ClearScope,
    pub store: StoreChoice,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confirm {
    pub title: String,
    pub detail: String,
    pub button: String,
}

/// The confirmation for a clear. A site scope clears the whole registrable domain, so the text
/// says so: "google.com, including mail.google.com" when the page is on a subdomain (`host`).
pub fn confirmation(
    req: &ClearRequest,
    site: Option<&str>,
    host: Option<&str>,
    profile: &str,
) -> Confirm {
    let site = req.scope.site().or(site);
    let what = match &req.scope {
        ClearScope::Cookies(CookieScope::ThisSite(_)) => "cookies".to_owned(),
        ClearScope::Cookies(CookieScope::Expired) => "expired cookies".into(),
        ClearScope::Cookies(CookieScope::All) | ClearScope::CookiesAndRefresh => {
            "all cookies".into()
        }
        ClearScope::Cookies(CookieScope::ThirdParty) => "third-party cookies".into(),
        ClearScope::Cookies(CookieScope::HighRisk) => "high-risk cookies".into(),
        ClearScope::Cache(CacheScope::ThisSite(_)) => "the cache".into(),
        ClearScope::Cache(CacheScope::Stale) => {
            "cached files. WebKit can't pick out only the old ones, so this clears the whole cache"
                .into()
        }
        ClearScope::Cache(CacheScope::Disk) => "the disk cache".into(),
        ClearScope::Cache(CacheScope::Memory) => "the memory cache".into(),
        ClearScope::Cache(CacheScope::All) => "all cached files".into(),
        ClearScope::Cache(CacheScope::PersonalData) => {
            "site storage (local storage, IndexedDB and similar)".into()
        }
        ClearScope::Cache(CacheScope::Favicons) => "saved site icons".into(),
        ClearScope::BrowsingHistory => "your browsing history".into(),
        ClearScope::AllWebsiteData => "all website data".into(),
        ClearScope::PrivacyCleanup => "expired and high-risk cookies and cached files".into(),
    };
    let (what, title_what) = match site {
        Some(s) if req.scope.site().is_some() => {
            let covers = match host {
                Some(h) if !h.eq_ignore_ascii_case(s) => format!("{s}, including {h}"),
                _ => format!("{s}, including all its subdomains"),
            };
            (format!("{what} for {covers}"), format!("{what} for {s}"))
        }
        _ => (what.clone(), what),
    };
    let where_ = match (&req.scope, req.store) {
        (ClearScope::BrowsingHistory, _) => String::new(),
        (_, StoreChoice::EveryProfile) => " in every profile".to_owned(),
        _ => format!(" in the {profile} profile"),
    };
    let mut detail = format!("This removes {what}{where_}. You can't undo this.");
    if matches!(
        req.scope,
        ClearScope::AllWebsiteData | ClearScope::PrivacyCleanup | ClearScope::CookiesAndRefresh
    ) || matches!(req.scope, ClearScope::Cookies(CookieScope::All))
    {
        detail.push_str(" Sites will sign you out.");
    }
    let mut title = format!("Clear {title_what}?");
    if let Some(first) = title.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    Confirm {
        title,
        detail,
        button: "Clear".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie(name: &str, third: bool, secure: bool) -> CookieFacts {
        CookieFacts {
            name: name.into(),
            domain: "x.test".into(),
            secure,
            http_only: false,
            same_site: None,
            third_party: third,
            session: false,
            expires: Some(100.0),
            size: 10,
        }
    }

    #[test]
    fn site_match_is_suffix_with_dot() {
        for ok in ["a.example.com", "example.com", ".example.com"] {
            assert!(site_matches(ok, "example.com"), "{ok}");
        }
        for bad in ["notexample.com", "example.com.evil.test"] {
            assert!(!site_matches(bad, "example.com"), "{bad}");
        }
        assert!(!site_matches("example.com", ""));
    }

    #[test]
    fn clear_request_maps_to_exact_data_types() {
        use DataKind::*;
        assert_eq!(
            kinds(&ClearScope::Cache(CacheScope::Disk)),
            vec![DiskCache, FetchCache]
        );
        assert_eq!(
            kinds(&ClearScope::Cache(CacheScope::PersonalData)),
            vec![LocalStorage, SessionStorage, IndexedDb, WebSql]
        );
        assert_eq!(
            kinds(&ClearScope::Cache(CacheScope::Memory)),
            vec![MemoryCache]
        );
        assert!(kinds(&ClearScope::Cache(CacheScope::Favicons)).is_empty());
        assert!(kinds(&ClearScope::BrowsingHistory).is_empty());
        assert_eq!(
            kinds(&ClearScope::PrivacyCleanup),
            vec![Cookies, DiskCache, MemoryCache, FetchCache]
        );
    }

    #[test]
    fn cookies_all_leaves_cache_alone() {
        assert_eq!(
            kinds(&ClearScope::Cookies(CookieScope::All)),
            vec![DataKind::Cookies]
        );
        assert_eq!(
            kinds(&ClearScope::CookiesAndRefresh),
            vec![DataKind::Cookies]
        );
    }

    #[test]
    fn all_website_data_includes_every_kind() {
        assert_eq!(kinds(&ClearScope::AllWebsiteData), ALL_KINDS.to_vec());
    }

    #[test]
    fn risk_high_for_insecure_third_party() {
        assert_eq!(risk(&cookie("sid", true, false)), CookieRisk::High);
        assert_eq!(risk(&cookie("_ga", false, true)), CookieRisk::High);
        assert_eq!(risk(&cookie("sid", true, true)), CookieRisk::Medium);
    }

    #[test]
    fn risk_low_for_first_party_secure() {
        assert_eq!(risk(&cookie("sid", false, true)), CookieRisk::Low);
    }

    #[test]
    fn expired_uses_expiry_not_session() {
        let mut c = cookie("a", false, true);
        assert!(is_expired(&c, 100.0));
        assert!(!is_expired(&c, 99.0));
        c.session = true;
        assert!(!is_expired(&c, 1e12));
        c.session = false;
        c.expires = None;
        assert!(!is_expired(&c, 1e12));
    }

    #[test]
    fn third_party_by_registrable_domain() {
        assert!(!is_third_party(".cdn.example.com", "www.example.com"));
        assert!(is_third_party("tracker.test", "example.com"));
    }

    #[test]
    fn confirmation_names_site_and_says_cannot_be_undone() {
        let r = ClearRequest {
            scope: ClearScope::Cookies(CookieScope::ThisSite("example.com".into())),
            store: StoreChoice::CurrentProfile,
        };
        let c = confirmation(&r, None, None, "Personal");
        assert_eq!(c.title, "Clear cookies for example.com?");
        assert!(c.detail.contains("example.com") && c.detail.contains("Personal"));
        assert!(
            c.detail
                .contains("example.com, including all its subdomains")
        );
        let c = confirmation(&r, None, Some("mail.example.com"), "Personal");
        assert!(c.detail.contains("example.com, including mail.example.com"));
        assert!(c.detail.contains("can't undo"));
        assert_eq!(c.button, "Clear");
    }

    #[test]
    fn confirmation_for_all_data_mentions_sign_out() {
        for scope in [ClearScope::AllWebsiteData, ClearScope::PrivacyCleanup] {
            let r = ClearRequest {
                scope,
                store: StoreChoice::EveryProfile,
            };
            let c = confirmation(&r, None, None, "Personal");
            assert!(c.detail.contains("sign you out") && c.detail.contains("every profile"));
        }
    }

    #[test]
    fn serde_round_trip_scopes() {
        let s = ClearScope::Cache(CacheScope::ThisSite("a.test".into()));
        let j = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<ClearScope>(&j).unwrap(), s);
    }

    #[test]
    fn ids_round_trip() {
        for s in [
            ClearScope::AllWebsiteData,
            ClearScope::Cache(CacheScope::Stale),
        ] {
            assert_eq!(ClearScope::parse(s.id(), None), Some(s));
        }
        assert_eq!(ClearScope::parse("cookies.this_site", None), None);
        assert_eq!(
            ClearScope::parse("cookies.this_site", Some("a.test"))
                .unwrap()
                .site(),
            Some("a.test")
        );
    }
}
