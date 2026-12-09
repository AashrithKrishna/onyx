//! Strong password generation ("Use a strong password"): length, character classes, and a
//! form that avoids look-alike characters. Uses the OS random source only.

use crate::random_below;

/// Options for [`generate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Clamped to 4..=128 (room for one of each class).
    pub length: usize,
    pub symbols: bool,
    /// Leave out 0 O o 1 l I | and similar look-alikes.
    pub avoid_ambiguous: bool,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            length: 20,
            symbols: true,
            avoid_ambiguous: false,
        }
    }
}

const AMBIGUOUS: &str = "0Oo1lI|`'\"";

fn classes(opts: &Options) -> Vec<Vec<char>> {
    let mut sets = vec![
        ('a'..='z').collect::<Vec<_>>(),
        ('A'..='Z').collect(),
        ('0'..='9').collect(),
    ];
    if opts.symbols {
        sets.push("!@#$%^&*()-_=+[]{};:,.?/~".chars().collect());
    }
    if opts.avoid_ambiguous {
        for s in &mut sets {
            s.retain(|c| !AMBIGUOUS.contains(*c));
        }
    }
    sets
}

/// A new random password with at least one character of every enabled class.
pub fn generate(opts: Options) -> String {
    let sets = classes(&opts);
    let len = opts.length.clamp(sets.len(), 128);
    let all: Vec<char> = sets.iter().flatten().copied().collect();
    let pick = |s: &[char]| s[random_below(s.len()).expect("OS random source")];
    let mut out: Vec<char> = sets.iter().map(|s| pick(s)).collect();
    while out.len() < len {
        out.push(pick(&all));
    }
    for i in (1..out.len()).rev() {
        out.swap(i, random_below(i + 1).expect("OS random source"));
    }
    out.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_20_with_every_class() {
        for _ in 0..200 {
            let p = generate(Options::default());
            assert_eq!(p.chars().count(), 20);
            assert!(p.chars().any(|c| c.is_ascii_lowercase()));
            assert!(p.chars().any(|c| c.is_ascii_uppercase()));
            assert!(p.chars().any(|c| c.is_ascii_digit()));
            assert!(p.chars().any(|c| !c.is_ascii_alphanumeric()));
        }
    }

    #[test]
    fn no_symbols_and_unambiguous() {
        for _ in 0..200 {
            let p = generate(Options {
                length: 12,
                symbols: false,
                avoid_ambiguous: true,
            });
            assert_eq!(p.len(), 12);
            assert!(p.chars().all(|c| c.is_ascii_alphanumeric()));
            assert!(!p.chars().any(|c| AMBIGUOUS.contains(c)));
        }
    }

    #[test]
    fn length_is_clamped_and_values_differ() {
        assert_eq!(
            generate(Options {
                length: 1,
                ..Options::default()
            })
            .len(),
            4
        );
        assert_eq!(
            generate(Options {
                length: 999,
                ..Options::default()
            })
            .len(),
            128
        );
        assert_ne!(generate(Options::default()), generate(Options::default()));
    }
}
