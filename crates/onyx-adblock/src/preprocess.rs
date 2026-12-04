//! Text passes every list goes through before anything parses it. Ports Nook's
//! `FilterPreprocessor.swift` and `FilterRemovals.swift`.

/// uBO tokens that are true for Onyx: WebKit content rules and uBO's scriptlets.
/// Every other token (env_firefox, env_chromium, env_mv3, cap_html_filtering...) is false.
const ENVIRONMENT: [&str; 2] = ["env_safari", "ext_ublock"];

/// CRLF to LF, then uBlock Origin's `!#if` / `!#else` / `!#endif`. adblock-rust reads the
/// directives as comments, so without this every branch of every conditional would load.
pub fn preprocess(text: &str) -> String {
    let text = if text.contains('\r') {
        text.replace("\r\n", "\n")
    } else {
        text.to_owned()
    };
    if !text.contains("!#if") {
        return text;
    }
    let mut branches: Vec<bool> = Vec::new();
    let mut kept: Vec<&str> = Vec::new();
    for line in text.split('\n') {
        if let Some(expr) = line.strip_prefix("!#if ") {
            branches.push(evaluate(expr));
        } else if line.starts_with("!#else") {
            if let Some(last) = branches.last_mut() {
                *last = !*last;
            }
        } else if line.starts_with("!#endif") {
            branches.pop();
        } else if !branches.contains(&false) {
            kept.push(line);
        }
    }
    kept.join("\n")
}

/// shortcut: no parentheses; a parenthesised condition drops its block. None of the lists use one.
fn evaluate(expression: &str) -> bool {
    let expression = expression.trim();
    if expression.contains('(') {
        return false;
    }
    expression.split("||").any(|clause| {
        clause.split("&&").all(|term| {
            let token = term.trim();
            match token.strip_prefix('!') {
                Some(t) => !ENVIRONMENT.contains(&t),
                None => ENVIRONMENT.contains(&token),
            }
        })
    })
}

/// The filters a removals file names: one per line, comments and blank lines aside.
pub fn removal_lines(file: &str) -> Vec<String> {
    file.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('!'))
        .map(str::to_owned)
        .collect()
}

/// `text` without the lines equal (after trimming) to one of `removals`. Returns the text
/// unchanged, with no line pass, when no removal occurs in it.
pub fn apply_removals(text: &str, removals: &[String]) -> String {
    let present: Vec<&str> = removals
        .iter()
        .map(String::as_str)
        .filter(|r| text.contains(r))
        .collect();
    if present.is_empty() {
        return text.to_owned();
    }
    text.split('\n')
        .filter(|l| !present.contains(&l.trim()))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_blocks_keep_only_safari_branches() {
        let quick_fixes = "!#if !env_mv3\n!#if !cap_html_filtering\n!#if env_firefox\n\
youtube.com##+js(json-prune, adPlacements playerAds)\n!#endif\n!#endif\n!#endif\n\
!#if !cap_html_filtering\nwww.youtube.com##+js(trusted-replace-fetch-response, x)\n!#else\n\
||www.youtube.com/youtubei/v1/player?$xhr\n!#endif\n!#if env_safari\n/^https:\\/\\/[a-f0-9][a-f0-9]\\./$doc\n\
!#else\n/^https:\\/\\/[a-f0-9]{2}\\./$doc\n!#endif\n||always.example^";
        let kept = preprocess(quick_fixes);
        assert_eq!(
            kept.split('\n').collect::<Vec<_>>(),
            [
                "www.youtube.com##+js(trusted-replace-fetch-response, x)",
                "/^https:\\/\\/[a-f0-9][a-f0-9]\\./$doc",
                "||always.example^",
            ]
        );
    }

    #[test]
    fn expressions() {
        assert!(evaluate("ext_ublock && !ext_ubol"));
        assert!(!evaluate("env_chromium || env_firefox"));
        assert!(evaluate("env_mobile || env_safari"));
        assert!(!evaluate("unknown_token"));
        assert!(!evaluate("!(env_safari)"));
    }

    #[test]
    fn plain_text_is_unchanged() {
        let plain = "||a.example^\n||b.example^";
        assert_eq!(preprocess(plain), plain);
    }

    #[test]
    fn crlf_is_normalised() {
        let crlf = "! Title: x\r\n!#if env_firefox\r\n||firefox.example^\r\n!#endif\r\n||a.example^$removeparam=gclid\r\n";
        assert_eq!(
            preprocess(crlf),
            "! Title: x\n||a.example^$removeparam=gclid\n"
        );
    }

    #[test]
    fn removals_drop_exact_lines_only() {
        let file = "! Title: removals\n! Expires: 6 hours\n\n~vipbox.pl,vipbox.*,vipboxtv.*##.position-absolute\n  ||t.co^\n";
        let removed = removal_lines(file);
        assert_eq!(
            removed,
            [
                "~vipbox.pl,vipbox.*,vipboxtv.*##.position-absolute",
                "||t.co^"
            ]
        );
        let list = "! a list\n||ads.example^\n~vipbox.pl,vipbox.*,vipboxtv.*##.position-absolute\n||t.co^$third-party\n  ||t.co^\nexample.com##.ad";
        assert_eq!(
            apply_removals(list, &removed),
            "! a list\n||ads.example^\n||t.co^$third-party\nexample.com##.ad"
        );
        let untouched = "||ads.example^\n||t.co^$third-party\n";
        assert_eq!(apply_removals(untouched, &removed), untouched);
        assert_eq!(apply_removals(list, &[]), list);
    }

    #[test]
    fn removals_ignore_comments_and_crlf() {
        assert_eq!(removal_lines("! x\r\n||t.co^\r\n"), ["||t.co^"]);
        assert!(removal_lines("! ||ads.example^\n\n").is_empty());
    }
}
