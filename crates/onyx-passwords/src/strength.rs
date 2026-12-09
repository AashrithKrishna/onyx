//! Password strength (the `zxcvbn` crate) and reuse detection for the Security check section.

/// 0 (very weak) to 4 (strong), as zxcvbn scores it.
pub type Score = u8;

/// Scores `password`.
pub fn score(password: &str) -> Score {
    zxcvbn::zxcvbn(password, &[]).score().into()
}

/// Groups of login ids that share one password (groups of two or more, in input order; empty
/// passwords are ignored).
pub fn reused(logins: &[(uuid::Uuid, &str)]) -> Vec<Vec<uuid::Uuid>> {
    let mut groups: Vec<(&str, Vec<uuid::Uuid>)> = Vec::new();
    for (id, pw) in logins.iter().filter(|(_, p)| !p.is_empty()) {
        match groups.iter_mut().find(|(p, _)| p == pw) {
            Some((_, ids)) => ids.push(*id),
            None => groups.push((pw, vec![*id])),
        }
    }
    groups
        .into_iter()
        .map(|(_, ids)| ids)
        .filter(|ids| ids.len() > 1)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn scores_weak_and_strong() {
        assert_eq!(score("password"), 0);
        assert!(score("123456") <= 1);
        assert_eq!(score("vK9#qL2$zX7!mP4@wR8^"), 4);
    }

    #[test]
    fn finds_reuse() {
        let (a, b, c, d, e) = (
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
        );
        let g = reused(&[(a, "x"), (b, "y"), (c, "x"), (d, ""), (e, "")]);
        assert_eq!(g, vec![vec![a, c]]);
        assert!(reused(&[(a, "x"), (b, "y")]).is_empty());
    }
}
