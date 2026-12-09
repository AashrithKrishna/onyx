//! The opt-in breach check (Have I Been Pwned k-anonymity): only the first 5 hex characters of
//! the password's SHA-1 ever leave the Mac. The network call itself is made by the app, off the
//! main thread; this module builds the prefix and reads the response.

/// (5-character prefix, 35-character suffix), uppercase hex. Stub: empty strings.
pub fn split_hash(_password: &str) -> (String, String) {
    (String::new(), String::new())
}

/// How many times `suffix` appears in the range response, 0 if absent. Stub: 0.
pub fn count_in_response(_response: &str, _suffix: &str) -> u64 {
    0
}
