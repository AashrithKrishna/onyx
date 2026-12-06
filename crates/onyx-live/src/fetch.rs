//! Fetching a live folder's entries through an injected [`Fetcher`]. Nothing here opens a socket.

use onyx_core::model::Date;
use onyx_core::swift_codable::to_unix;
use url::Url;

use crate::options::{Credentials, LiveOptions};
use crate::source::{LiveEntry, LiveError, LiveKind};
use crate::{asana, feed, github};

#[derive(Clone, Debug)]
pub struct Request {
    pub url: Url,
    pub headers: Vec<(String, String)>,
}

#[derive(Clone, Debug)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
    /// Where the body came from after redirects; `None` means the request URL.
    pub final_url: Option<Url>,
}

/// A transport failure (DNS, timeout, TLS). Never carries request headers.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct FetchError(pub String);

pub trait Fetcher {
    fn get(&self, req: &Request) -> Result<Response, FetchError>;
}

impl<F: Fn(&Request) -> Result<Response, FetchError>> Fetcher for F {
    fn get(&self, req: &Request) -> Result<Response, FetchError> {
        self(req)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fetched {
    pub entries: Vec<LiveEntry>,
    /// A feed's own title, for naming the folder.
    pub title: Option<String>,
}

const LIMIT: usize = 25;

/// Entries for one folder. Any failure is an `Err`: callers must not reconcile on it, or every
/// tab in the folder would close.
pub fn fetch(
    kind: &LiveKind,
    options: &LiveOptions,
    creds: &Credentials,
    fetcher: &dyn Fetcher,
    now: Date,
) -> Result<Fetched, LiveError> {
    let plain = |entries| Fetched {
        entries,
        title: None,
    };
    match kind {
        LiveKind::GithubPulls | LiveKind::GithubIssues => {
            let token = creds.github.as_deref().ok_or(LiveError::NoToken)?;
            let mut all: Vec<LiveEntry> = Vec::new();
            for q in github_queries(kind, options)? {
                let mut url =
                    Url::parse("https://api.github.com/search/issues").expect("static url");
                url.query_pairs_mut()
                    .append_pair("q", &q)
                    .append_pair("per_page", "50");
                let body = get_ok(fetcher, github_request(url, token), &[401, 403, 404])?.body;
                for e in github::search_items(&body, kind)? {
                    if !all.iter().any(|x| x.url == e.url) {
                        all.push(e);
                    }
                }
            }
            all.truncate(options.max_items);
            Ok(plain(all))
        }
        LiveKind::GithubNotifications => {
            let token = creds.github.as_deref().ok_or(LiveError::NoToken)?;
            let url = Url::parse("https://api.github.com/notifications").expect("static url");
            let body = get_ok(fetcher, github_request(url, token), &[401, 403, 404])?.body;
            let mut all = github::notifications(&body)?;
            all.truncate(options.max_items);
            Ok(plain(all))
        }
        LiveKind::AsanaTasks => {
            let token = creds.asana.as_deref().ok_or(LiveError::NoToken)?;
            let get = |path: &str| {
                let url = Url::parse(&format!("https://app.asana.com/api/1.0{path}"))
                    .map_err(|e| LiveError::Failed(e.to_string()))?;
                let headers = vec![
                    ("Authorization".into(), format!("Bearer {token}")),
                    ("Accept".into(), "application/json".into()),
                ];
                get_ok(fetcher, Request { url, headers }, &[401, 403]).map(|r| r.body)
            };
            let mut tasks = Vec::new();
            for ws in asana::workspaces(&get("/users/me?opt_fields=workspaces")?)? {
                let path = format!(
                    "/tasks?assignee=me&workspace={ws}&completed_since=now&opt_fields=name,permalink_url,due_on,completed"
                );
                tasks.extend(asana::tasks(&get(&path)?)?);
            }
            Ok(plain(asana::rank(tasks, LIMIT.min(options.max_items))))
        }
        LiveKind::Feed(url) => {
            let headers = vec![(
                "Accept".into(),
                "application/rss+xml, application/atom+xml, application/xml;q=0.9, */*;q=0.8"
                    .into(),
            )];
            let resp = get_ok(
                fetcher,
                Request {
                    url: url.clone(),
                    headers,
                },
                &[],
            )?;
            // Relative links resolve against where the feed was finally served from.
            let parsed = feed::parse(&resp.body, resp.final_url.as_ref().unwrap_or(url))?;
            let entries = feed::select(
                parsed.items,
                to_unix(now) as i64,
                options.time_range,
                options.max_items,
            );
            Ok(Fetched {
                entries,
                title: parsed.title,
            })
        }
    }
}

/// Zen's search queries: one per enabled filter, results merged by the caller.
pub fn github_queries(kind: &LiveKind, options: &LiveOptions) -> Result<Vec<String>, LiveError> {
    let pulls = *kind == LiveKind::GithubPulls;
    let mut base = vec![
        if pulls { "is:pr" } else { "is:issue" }.to_owned(),
        "is:open".into(),
        "archived:false".into(),
        "sort:updated-desc".into(),
    ];
    if pulls && !options.include_drafts {
        base.push("draft:false".into());
    }
    base.extend(
        options
            .repo_excludes
            .iter()
            .map(|r| r.trim())
            .filter(|r| !r.is_empty())
            .map(|r| format!("-repo:{r}")),
    );
    let filters = [
        (options.author_me, "author:@me"),
        (options.assigned_me, "assignee:@me"),
        (
            options.review_requested && pulls,
            "user-review-requested:@me",
        ),
    ];
    let queries: Vec<String> = filters
        .into_iter()
        .filter(|(on, _)| *on)
        .map(|(_, f)| format!("{} {f}", base.join(" ")))
        .collect();
    if queries.is_empty() {
        Err(LiveError::NoFilter)
    } else {
        Ok(queries)
    }
}

fn github_request(url: Url, token: &str) -> Request {
    Request {
        url,
        headers: vec![
            ("Authorization".into(), format!("Bearer {token}")),
            ("Accept".into(), "application/vnd.github+json".into()),
            ("X-GitHub-Api-Version".into(), "2022-11-28".into()),
            ("User-Agent".into(), "onyx".into()),
        ],
    }
}

/// The body of a 200 response. `signed_out` statuses mean the token was refused; anything else
/// is a failure that names the status only (never the request).
fn get_ok(fetcher: &dyn Fetcher, req: Request, signed_out: &[u16]) -> Result<Response, LiveError> {
    let resp = fetcher.get(&req).map_err(|e| LiveError::Failed(e.0))?;
    match resp.status {
        200 => Ok(resp),
        s if signed_out.contains(&s) => Err(LiveError::SignedOut),
        s => Err(LiveError::Failed(format!("HTTP {s}"))),
    }
}

/// Blocking ureq transport: 20 s timeout. Requests carrying an `Authorization` header follow no
/// redirects, so a token never travels to another host.
#[cfg(feature = "http")]
pub struct UreqFetcher {
    plain: ureq::Agent,
    authed: ureq::Agent,
}

#[cfg(feature = "http")]
impl Default for UreqFetcher {
    fn default() -> Self {
        let agent = |redirects: u32| {
            ureq::Agent::config_builder()
                .http_status_as_error(false)
                .max_redirects(redirects)
                .timeout_global(Some(std::time::Duration::from_secs(20)))
                .build()
                .new_agent()
        };
        Self {
            plain: agent(5),
            authed: agent(0),
        }
    }
}

#[cfg(feature = "http")]
impl Fetcher for UreqFetcher {
    fn get(&self, req: &Request) -> Result<Response, FetchError> {
        let authed = req
            .headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("authorization"));
        let agent = if authed { &self.authed } else { &self.plain };
        let mut builder = agent.get(req.url.as_str());
        for (k, v) in &req.headers {
            builder = builder.header(k, v);
        }
        // The error text from ureq names the URL and cause, not headers.
        let mut resp = builder.call().map_err(|e| FetchError(e.to_string()))?;
        let status = resp.status().as_u16();
        let final_url = ureq::ResponseExt::get_uri(&resp).to_string().parse().ok();
        let body = resp
            .body_mut()
            .read_to_vec()
            .map_err(|e| FetchError(e.to_string()))?;
        Ok(Response {
            status,
            body,
            final_url,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const NOW: Date = 1_796_378_400.0 + 3600.0 - onyx_core::swift_codable::APPLE_EPOCH_OFFSET;

    struct Canned {
        seen: RefCell<Vec<Request>>,
        reply: Box<dyn Fn(&Request) -> Response>,
    }
    impl Canned {
        fn new(reply: impl Fn(&Request) -> Response + 'static) -> Self {
            Self {
                seen: RefCell::default(),
                reply: Box::new(reply),
            }
        }
    }
    impl Fetcher for Canned {
        fn get(&self, req: &Request) -> Result<Response, FetchError> {
            self.seen.borrow_mut().push(req.clone());
            Ok((self.reply)(req))
        }
    }
    fn ok(body: &str) -> Response {
        Response {
            status: 200,
            body: body.as_bytes().to_vec(),
            final_url: None,
        }
    }
    fn creds() -> Credentials {
        Credentials {
            github: Some("ghp_fake".into()),
            asana: Some("asana_fake".into()),
        }
    }
    fn query_of(r: &Request) -> String {
        r.url
            .query_pairs()
            .find(|(k, _)| k == "q")
            .unwrap()
            .1
            .into_owned()
    }

    #[test]
    fn pulls_one_query_per_enabled_filter_merged_and_deduped() {
        let opts = LiveOptions {
            author_me: true,
            review_requested: true,
            include_drafts: false,
            repo_excludes: ["bad/repo".to_owned()].into(),
            ..Default::default()
        };
        let f = Canned::new(|_| {
            ok(r#"{"items":[{"html_url":"https://github.com/o/r/pull/1","title":"One"}]}"#)
        });
        let got = fetch(&LiveKind::GithubPulls, &opts, &creds(), &f, NOW).unwrap();
        assert_eq!(got.entries.len(), 1);
        let qs: Vec<String> = f.seen.borrow().iter().map(query_of).collect();
        assert_eq!(qs.len(), 3);
        for q in &qs {
            assert!(
                q.starts_with(
                    "is:pr is:open archived:false sort:updated-desc draft:false -repo:bad/repo "
                ),
                "{q}"
            );
        }
        assert!(
            qs[0].ends_with("author:@me")
                && qs[1].ends_with("assignee:@me")
                && qs[2].ends_with("user-review-requested:@me")
        );
    }

    #[test]
    fn all_filters_off_is_no_filter() {
        let opts = LiveOptions {
            assigned_me: false,
            ..Default::default()
        };
        let f = Canned::new(|_| ok("{}"));
        assert_eq!(
            fetch(&LiveKind::GithubPulls, &opts, &creds(), &f, NOW),
            Err(LiveError::NoFilter)
        );
        assert!(f.seen.borrow().is_empty());
    }

    #[test]
    fn issues_never_get_draft_filter_or_review_query() {
        let opts = LiveOptions {
            include_drafts: false,
            review_requested: true,
            ..Default::default()
        };
        let qs = github_queries(&LiveKind::GithubIssues, &opts).unwrap();
        assert_eq!(qs.len(), 1);
        assert!(qs[0].starts_with("is:issue ") && !qs[0].contains("draft:false"));
    }

    #[test]
    fn bearer_token_sent_only_to_api_host() {
        let f = Canned::new(|_| ok("[]"));
        fetch(
            &LiveKind::GithubNotifications,
            &LiveOptions::default(),
            &creds(),
            &f,
            NOW,
        )
        .unwrap();
        let seen = f.seen.borrow();
        assert_eq!(seen[0].url.as_str(), "https://api.github.com/notifications");
        assert!(
            seen[0]
                .headers
                .contains(&("Authorization".into(), "Bearer ghp_fake".into()))
        );
        let feed = Canned::new(|_| ok("<rss><channel></channel></rss>"));
        let kind = LiveKind::Feed(Url::parse("https://e.com/f").unwrap());
        fetch(&kind, &LiveOptions::default(), &creds(), &feed, NOW).unwrap();
        assert!(
            feed.seen.borrow()[0]
                .headers
                .iter()
                .all(|(k, _)| k != "Authorization")
        );
    }

    #[test]
    fn missing_token_is_no_token_and_makes_no_request() {
        let f = Canned::new(|_| ok("{}"));
        let none = Credentials::default();
        for kind in [
            LiveKind::GithubPulls,
            LiveKind::GithubIssues,
            LiveKind::GithubNotifications,
            LiveKind::AsanaTasks,
        ] {
            assert_eq!(
                fetch(&kind, &LiveOptions::default(), &none, &f, NOW),
                Err(LiveError::NoToken)
            );
        }
        assert!(f.seen.borrow().is_empty());
    }

    #[test]
    fn status_401_is_signed_out_and_500_is_failed_not_empty() {
        let status = |s| {
            Canned::new(move |_| Response {
                status: s,
                body: vec![],
                final_url: None,
            })
        };
        let run = |f: &Canned| {
            fetch(
                &LiveKind::GithubNotifications,
                &LiveOptions::default(),
                &creds(),
                f,
                NOW,
            )
        };
        assert_eq!(run(&status(401)), Err(LiveError::SignedOut));
        match run(&status(500)) {
            Err(LiveError::Failed(m)) => assert!(!m.contains("ghp_fake")),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn notifications_map_to_pages() {
        let f = Canned::new(|_| {
            ok(r#"[{"subject":{"title":"T","url":"https://api.github.com/repos/o/r/pulls/2"}}]"#)
        });
        let got = fetch(
            &LiveKind::GithubNotifications,
            &LiveOptions::default(),
            &creds(),
            &f,
            NOW,
        )
        .unwrap();
        assert_eq!(got.entries[0].url.as_str(), "https://github.com/o/r/pull/2");
    }

    #[test]
    fn asana_walks_workspaces() {
        let f = Canned::new(|r| {
            if r.url.path().ends_with("/users/me") {
                ok(r#"{"data":{"workspaces":[{"gid":"1"},{"gid":"2"}]}}"#)
            } else if r.url.query().unwrap().contains("workspace=1") {
                ok(
                    r#"{"data":[{"name":"B","permalink_url":"https://app.asana.com/0/1/20","due_on":"2026-12-09"}]}"#,
                )
            } else {
                ok(
                    r#"{"data":[{"name":"A","permalink_url":"https://app.asana.com/0/2/21","due_on":"2026-12-07"}]}"#,
                )
            }
        });
        let got = fetch(
            &LiveKind::AsanaTasks,
            &LiveOptions::default(),
            &creds(),
            &f,
            NOW,
        )
        .unwrap();
        let titles: Vec<_> = got.entries.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(titles, ["A", "B"]);
        assert_eq!(f.seen.borrow().len(), 3);
    }

    #[test]
    fn feed_returns_own_title_and_applies_options() {
        let xml = r#"<rss><channel><title>Blog</title>
          <item><title>New</title><link>https://e.com/1</link><pubDate>Fri, 04 Dec 2026 10:00:00 GMT</pubDate></item>
          <item><title>Old</title><link>https://e.com/2</link><pubDate>Mon, 01 Jan 2024 00:00:00 GMT</pubDate></item></channel></rss>"#;
        let f = Canned::new(move |_| ok(xml));
        let opts = LiveOptions {
            time_range: std::time::Duration::from_secs(86_400),
            ..Default::default()
        };
        let kind = LiveKind::Feed(Url::parse("https://e.com/feed").unwrap());
        let got = fetch(&kind, &opts, &creds(), &f, NOW).unwrap();
        assert_eq!(got.title.as_deref(), Some("Blog"));
        assert_eq!(got.entries.len(), 1);
    }

    #[test]
    fn feed_relative_links_use_redirect_destination() {
        let xml =
            r#"<rss><channel><item><title>T</title><link>story</link></item></channel></rss>"#;
        let f = Canned::new(move |_| Response {
            status: 200,
            body: xml.as_bytes().to_vec(),
            final_url: Some(Url::parse("https://blog.test/news/feed.xml").unwrap()),
        });
        let kind = LiveKind::Feed(Url::parse("https://feeds.test/feed").unwrap());
        let got = fetch(&kind, &LiveOptions::default(), &creds(), &f, NOW).unwrap();
        assert_eq!(got.entries[0].url.as_str(), "https://blog.test/news/story");
    }

    #[test]
    fn feed_non_200_and_non_feed_are_failed() {
        let kind = LiveKind::Feed(Url::parse("https://e.com/feed").unwrap());
        let f = Canned::new(|_| Response {
            status: 503,
            body: vec![],
            final_url: None,
        });
        assert!(matches!(
            fetch(&kind, &LiveOptions::default(), &creds(), &f, NOW),
            Err(LiveError::Failed(_))
        ));
        let g = Canned::new(|_| ok("<html>oops</html>"));
        assert!(matches!(
            fetch(&kind, &LiveOptions::default(), &creds(), &g, NOW),
            Err(LiveError::Failed(_))
        ));
    }
}
