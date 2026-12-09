//! Password strength (the `zxcvbn` crate) and reuse detection for the Security check section.

/// 0 (very weak) to 4 (strong), as zxcvbn scores it.
pub type Score = u8;

/// Scores `password`. Stub: returns 0 until the strength builder fills it in.
pub fn score(_password: &str) -> Score {
    0
}

/// Groups of login ids that share one password. Stub: empty.
pub fn reused(_logins: &[(uuid::Uuid, &str)]) -> Vec<Vec<uuid::Uuid>> {
    Vec::new()
}
