//! Load failures: which kind, and Onyx's own words for it. The page never supplies the text.

use url::Url;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Offline,
    HostNotFound,
    NoAnswer,
    Certificate,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadError {
    pub url: Url,
    pub kind: Kind,
    /// The system's description, for logs; never shown as the page's words.
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorCopy {
    pub title: String,
    pub detail: String,
    pub retry_label: String,
    pub hint: String,
}

const URL_DOMAIN: &str = "NSURLErrorDomain";
const WEBKIT_DOMAIN: &str = "WebKitErrorDomain";

/// `None` for a load that was cancelled or taken over (no page to show).
pub fn classify(
    domain: &str,
    code: i64,
    failing_url: Option<Url>,
    attempted: Url,
    message: &str,
) -> Option<LoadError> {
    if (domain == URL_DOMAIN && code == -999)
        || (domain == WEBKIT_DOMAIN && matches!(code, 102 | 104))
    {
        return None;
    }
    let kind = if domain != URL_DOMAIN {
        Kind::Other
    } else {
        match code {
            -1009 | -1018 | -1019 | -1020 => Kind::Offline,
            -1003 | -1006 => Kind::HostNotFound,
            -1001 | -1004 | -1005 => Kind::NoAnswer,
            -1204..=-1200 => Kind::Certificate,
            _ => Kind::Other,
        }
    };
    Some(LoadError {
        url: failing_url.unwrap_or(attempted),
        kind,
        message: message.to_owned(),
    })
}

pub fn copy(e: &LoadError) -> ErrorCopy {
    let host = e.url.host_str().unwrap_or("this page").to_owned();
    let (title, detail, hint) = match e.kind {
        Kind::Offline => (
            "You're offline",
            "Onyx can't reach the internet.".to_owned(),
            "Check your connection.",
        ),
        Kind::HostNotFound => (
            "Can't find the server",
            format!("Onyx can't find {host}."),
            "Check the address for typing mistakes.",
        ),
        Kind::NoAnswer => (
            "The server isn't responding",
            format!("{host} took too long to answer or refused the connection."),
            "Try again in a moment.",
        ),
        Kind::Certificate => (
            "The connection isn't private.",
            format!("Onyx can't verify that {host} is who it says it is."),
            "Go back to stay safe.",
        ),
        Kind::Other => (
            "Can't open this page",
            format!("Something went wrong loading {host}."),
            "If it keeps happening, check the address.",
        ),
    };
    ErrorCopy {
        title: title.into(),
        detail,
        retry_label: "Try again".into(),
        hint: hint.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }
    fn kind(domain: &str, code: i64) -> Option<Kind> {
        classify(domain, code, None, u("https://a.test/"), "m").map(|e| e.kind)
    }

    #[test]
    fn cancelled_and_frame_interrupted_return_none() {
        assert_eq!(kind(URL_DOMAIN, -999), None);
        assert_eq!(kind(WEBKIT_DOMAIN, 102), None);
        assert_eq!(kind(WEBKIT_DOMAIN, 104), None);
        assert_eq!(kind(URL_DOMAIN, 102), Some(Kind::Other));
    }

    #[test]
    fn offline_codes_map_to_offline() {
        assert_eq!(kind(URL_DOMAIN, -1009), Some(Kind::Offline));
        assert_eq!(kind(URL_DOMAIN, -1020), Some(Kind::Offline));
    }

    #[test]
    fn dns_codes_map_to_host_not_found() {
        assert_eq!(kind(URL_DOMAIN, -1003), Some(Kind::HostNotFound));
        assert_eq!(kind(URL_DOMAIN, -1006), Some(Kind::HostNotFound));
    }

    #[test]
    fn timeouts_map_to_no_answer() {
        for c in [-1001, -1004, -1005] {
            assert_eq!(kind(URL_DOMAIN, c), Some(Kind::NoAnswer));
        }
    }

    #[test]
    fn tls_codes_map_to_certificate() {
        for c in -1204..=-1200 {
            assert_eq!(kind(URL_DOMAIN, c), Some(Kind::Certificate));
        }
    }

    #[test]
    fn unknown_code_is_other() {
        assert_eq!(kind(URL_DOMAIN, -42), Some(Kind::Other));
        assert_eq!(kind("Custom", -1009), Some(Kind::Other));
    }

    #[test]
    fn certificate_copy_has_no_proceed_text() {
        let e = classify(URL_DOMAIN, -1202, None, u("https://bad.test/"), "m").unwrap();
        let c = copy(&e);
        let all = format!("{} {} {} {}", c.title, c.detail, c.retry_label, c.hint).to_lowercase();
        assert!(!all.contains("proceed") && !all.contains("continue anyway"));
        assert_eq!(c.title, "The connection isn't private.");
    }

    #[test]
    fn failing_url_overrides_attempted() {
        let e = classify(
            URL_DOMAIN,
            -1003,
            Some(u("https://real.test/")),
            u("https://a.test/"),
            "m",
        )
        .unwrap();
        assert_eq!(e.url.host_str(), Some("real.test"));
        assert!(copy(&e).detail.contains("real.test"));
    }

    #[test]
    fn copy_never_includes_the_system_message() {
        let e = classify(URL_DOMAIN, -1, None, u("https://a.test/"), "EVIL TEXT").unwrap();
        assert!(!copy(&e).detail.contains("EVIL"));
    }
}
