//! The opt-in breach check (Have I Been Pwned k-anonymity): only the first 5 hex characters of
//! the password's SHA-1 ever leave the Mac. The network call itself is made by the app, off the
//! main thread; this module builds the prefix and reads the response.

use sha1::{Digest, Sha1};

/// (5-character prefix, 35-character suffix), uppercase hex of the password's SHA-1.
pub fn split_hash(password: &str) -> (String, String) {
    let hex = data_encoding::HEXUPPER.encode(&Sha1::digest(password.as_bytes()));
    let (p, s) = hex.split_at(5);
    (p.to_owned(), s.to_owned())
}

/// How many times `suffix` appears in the range response (`SUFFIX:COUNT` lines), 0 if absent.
/// Padding rows (count 0) and malformed lines count as 0.
pub fn count_in_response(response: &str, suffix: &str) -> u64 {
    response
        .lines()
        .filter_map(|l| l.trim().split_once(':'))
        .find(|(s, _)| s.trim().eq_ignore_ascii_case(suffix))
        .and_then(|(_, c)| c.trim().parse().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_sha1() {
        // SHA-1("password") = 5BAA61E4C9B93F3F0682250B6CF8331B7EE68FD8
        let (p, s) = split_hash("password");
        assert_eq!(p, "5BAA6");
        assert_eq!(s, "1E4C9B93F3F0682250B6CF8331B7EE68FD8");
        assert_eq!(s.len(), 35);
    }

    #[test]
    fn counts_from_fake_response() {
        let (_, s) = split_hash("password");
        let resp = format!(
            "0018A45C4D1DEF81644B54AB7F969B88D65:1\r\n{}:9545824\r\n011053FD0102E94D6AE2F8B83D76FAF94F6:0\r\ngarbage\r\n",
            s.to_lowercase()
        );
        assert_eq!(count_in_response(&resp, &s), 9_545_824);
        assert_eq!(
            count_in_response(&resp, "0018A45C4D1DEF81644B54AB7F969B88D65"),
            1
        );
        assert_eq!(
            count_in_response(&resp, "011053FD0102E94D6AE2F8B83D76FAF94F6"),
            0
        );
        assert_eq!(
            count_in_response(&resp, "FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF"),
            0
        );
        assert_eq!(count_in_response("", &s), 0);
    }
}
