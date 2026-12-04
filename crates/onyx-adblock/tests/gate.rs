//! Step 7 gate on the bundled lists: compile, ad page, tracking params, OAuth exemption.

use onyx_adblock::{
    CHUNK_SIZE, bundled_lists, compile_rule_lists, is_oauth_flow, skip_redirect,
    strip_tracking_params,
};
use regex::RegexBuilder;
use serde_json::Value;
use std::time::Instant;
use url::Url;

/// A request on a page, as WebKit sees it.
struct Req {
    url: &'static str,
    kind: &'static str,
    third_party: bool,
}

/// The longest run of literal characters outside groups and classes, lowercased, used to
/// skip compiling regexes that cannot match. Characters made optional by `?`/`*` end a run.
fn required_literal(pattern: &str) -> String {
    let (mut best, mut run) = (String::new(), String::new());
    let mut chars = pattern.chars().peekable();
    let mut depth = 0i32;
    let mut in_class = false;
    let flush = |run: &mut String, best: &mut String| {
        if run.len() > best.len() {
            *best = run.clone();
        }
        run.clear();
    };
    while let Some(c) = chars.next() {
        let literal = match c {
            '\\' => chars.next().filter(|n| !n.is_ascii_alphanumeric()),
            '[' => {
                in_class = true;
                None
            }
            ']' => {
                in_class = false;
                None
            }
            '(' => {
                depth += 1;
                None
            }
            ')' => {
                depth -= 1;
                None
            }
            c if c.is_ascii_alphanumeric() || "-_=&%,;:~@!/".contains(c) => Some(c),
            _ => None,
        };
        match literal {
            Some(l) if depth == 0 && !in_class => {
                if matches!(chars.peek(), Some('?') | Some('*')) {
                    flush(&mut run, &mut best);
                } else {
                    run.push(l.to_ascii_lowercase());
                }
            }
            _ => flush(&mut run, &mut best),
        }
    }
    flush(&mut run, &mut best);
    best
}

fn domain_matches(host: &str, entry: &str) -> bool {
    match entry.strip_prefix('*') {
        Some(d) => host == d || host.ends_with(&format!(".{d}")),
        None => host == entry,
    }
}

fn trigger_matches(t: &Value, req: &Req, page_host: &str) -> bool {
    if t.get("if-top-url").is_some() || t.get("unless-top-url").is_some() {
        return false; // not evaluated here; conservative
    }
    if let Some(types) = t["resource-type"].as_array()
        && !types.iter().any(|v| v == req.kind)
    {
        return false;
    }
    if let Some(load) = t["load-type"].as_array() {
        let wanted = if req.third_party {
            "third-party"
        } else {
            "first-party"
        };
        if !load.iter().any(|v| v == wanted) {
            return false;
        }
    }
    if let Some(ds) = t["if-domain"].as_array()
        && !ds
            .iter()
            .any(|d| domain_matches(page_host, d.as_str().unwrap_or("")))
    {
        return false;
    }
    if let Some(ds) = t["unless-domain"].as_array()
        && ds
            .iter()
            .any(|d| domain_matches(page_host, d.as_str().unwrap_or("")))
    {
        return false;
    }
    let filter = t["url-filter"].as_str().unwrap_or("");
    let literal = required_literal(filter);
    if !req.url.to_ascii_lowercase().contains(&literal) {
        return false;
    }
    let case_sensitive = t["url-filter-is-case-sensitive"].as_bool().unwrap_or(false);
    RegexBuilder::new(filter)
        .case_insensitive(!case_sensitive)
        .build()
        .is_ok_and(|re| re.is_match(req.url))
}

/// WebKit's verdict across independent lists: blocked if any list ends on `block`.
fn blocked(chunks: &[Vec<Value>], req: &Req, page_host: &str) -> bool {
    chunks.iter().any(|rules| {
        let mut block = false;
        for r in rules {
            if trigger_matches(&r["trigger"], req, page_host) {
                match r["action"]["type"].as_str() {
                    Some("block") => block = true,
                    Some("ignore-previous-rules") => block = false,
                    _ => {}
                }
            }
        }
        block
    })
}

const PAGE_HOST: &str = "news.example";

const ADS: [Req; 4] = [
    Req {
        url: "https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js?client=ca-pub-0",
        kind: "script",
        third_party: true,
    },
    Req {
        url: "https://www.googletagmanager.com/gtag/js?id=G-TEST",
        kind: "script",
        third_party: true,
    },
    Req {
        url: "https://ib.adnxs.com/ut/v3/prebid",
        kind: "raw",
        third_party: true,
    },
    Req {
        url: "https://c.amazon-adsystem.com/aax2/apstag.js",
        kind: "script",
        third_party: true,
    },
];

const CONTENT: [Req; 4] = [
    Req {
        url: "https://news.example/",
        kind: "document",
        third_party: false,
    },
    Req {
        url: "https://news.example/static/app.js",
        kind: "script",
        third_party: false,
    },
    Req {
        url: "https://news.example/images/story-photo.jpg",
        kind: "image",
        third_party: false,
    },
    Req {
        url: "https://cdn.jsdelivr.net/npm/react@18.3.1/umd/react.production.min.js",
        kind: "script",
        third_party: true,
    },
];

fn parse(chunks: &[String]) -> Vec<Vec<Value>> {
    chunks
        .iter()
        .map(|c| serde_json::from_str(c).expect("chunk is JSON"))
        .collect()
}

#[test]
fn bundled_compile_produces_chunks_and_blocks_the_test_page_ads() {
    let lists = bundled_lists();
    let start = Instant::now();
    let compiled = compile_rule_lists(&lists, &[]);
    let took = start.elapsed();
    eprintln!(
        "compile: {} rules in {} chunks, {} skipped, {} unconverted, {took:?}",
        compiled.rule_count,
        compiled.chunks.len(),
        compiled.skipped,
        compiled.unconverted
    );
    assert!(!compiled.chunks.is_empty());
    assert!(compiled.rule_count > 10_000);
    let chunks = parse(&compiled.chunks);
    assert!(
        chunks
            .iter()
            .all(|c| !c.is_empty() && c.len() <= CHUNK_SIZE)
    );

    for ad in &ADS {
        assert!(
            blocked(&chunks, ad, PAGE_HOST),
            "ad not blocked: {}",
            ad.url
        );
    }
    for ok in &CONTENT {
        assert!(
            !blocked(&chunks, ok, PAGE_HOST),
            "content blocked: {}",
            ok.url
        );
    }

    // The same page allowlisted: nothing on it is blocked.
    let allowed = compile_rule_lists(&lists, &[PAGE_HOST.to_string()]);
    let chunks = parse(&allowed.chunks);
    for ad in &ADS {
        assert!(
            !blocked(&chunks, ad, PAGE_HOST),
            "allowlisted page still blocks {}",
            ad.url
        );
    }
    // ...while another page still blocks.
    assert!(blocked(&chunks, &ADS[0], "other.example"));
}

#[test]
fn tracking_params_stripped() {
    let url = Url::parse(
        "https://shop.example/item?id=7&utm_source=news&utm_medium=email&utm_campaign=x&fbclid=abc&gclid=def",
    )
    .unwrap();
    let out = strip_tracking_params(&url).expect("params stripped");
    assert_eq!(out.as_str(), "https://shop.example/item?id=7");
    assert_eq!(
        strip_tracking_params(&Url::parse("https://shop.example/item?id=7").unwrap()),
        None
    );
}

#[test]
fn oauth_hosts_exempt() {
    let sign_in = Url::parse(
        "https://accounts.google.com/o/oauth2/v2/auth?client_id=1&redirect_uri=https%3A%2F%2Fapp.example&utm_source=x&gclid=y",
    )
    .unwrap();
    assert!(is_oauth_flow(&sign_in));
    assert_eq!(strip_tracking_params(&sign_in), None);
    assert_eq!(skip_redirect(&sign_in), None);
}

#[test]
fn literal_prefilter_is_sound_on_samples() {
    assert_eq!(
        required_literal(r"^https?://ads\.example\.com/"),
        "://ads.example.com/"
    );
    assert_eq!(
        required_literal(r"^[^:]+:(//)?([^/]+\.)?adnxs\.com"),
        "adnxs.com"
    );
    assert_eq!(required_literal(r"colou?r"), "colo");
}
