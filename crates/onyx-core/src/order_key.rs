//! Sort keys ported from NookTabsCore's `OrderKey.swift`.

use serde::{Deserialize, Serialize};

const ALPHABET: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
const BASE: u8 = 62;

/// A sort position that always has room for another key between two neighbours.
///
/// Keys are base-62 fractions (`"V"` is 0.5) with no trailing `'0'` digit, compared as plain
/// strings. Inserting between two siblings writes only the moved item.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct OrderKey(pub String);

impl OrderKey {
    /// A key strictly between `lower` and `upper`; `None` is the open end of the list.
    /// Returns `None` when `lower >= upper` or either key is malformed: callers renumber.
    pub fn between(lower: Option<&OrderKey>, upper: Option<&OrderKey>) -> Option<OrderKey> {
        let a = digits(lower)?;
        let b = digits(upper)?;
        if let (Some(lower), Some(upper)) = (lower, upper)
            && lower >= upper
        {
            return None;
        }
        let out = midpoint(a.as_deref().unwrap_or(&[]), b.as_deref());
        Some(OrderKey(
            out.iter().map(|&d| ALPHABET[d as usize] as char).collect(),
        ))
    }

    /// `count` evenly spread keys, used when siblings must be renumbered.
    pub fn sequence(count: usize) -> Vec<OrderKey> {
        let mut keys: Vec<OrderKey> = Vec::with_capacity(count);
        for _ in 0..count {
            let next = OrderKey::between(keys.last(), None).expect("appending after a valid key");
            keys.push(next);
        }
        keys
    }
}

/// `None` key -> `Some(None)`; malformed -> `None`.
fn digits(key: Option<&OrderKey>) -> Option<Option<Vec<u8>>> {
    let Some(key) = key else { return Some(None) };
    let out = key
        .0
        .bytes()
        .map(|c| ALPHABET.iter().position(|&a| a == c).map(|v| v as u8))
        .collect::<Option<Vec<u8>>>()?;
    match out.last() {
        Some(&last) if last != 0 => Some(Some(out)),
        _ => None,
    }
}

/// Midpoint of two base-62 fractions `a < b`; `b == None` is 1.0. Linear in key length.
fn midpoint(lower: &[u8], upper: Option<&[u8]>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut a = lower;
    let mut b = upper;
    if let Some(up) = b {
        let mut n = 0;
        while n < up.len() && a.get(n).copied().unwrap_or(0) == up[n] {
            n += 1;
        }
        out.extend_from_slice(&up[..n]);
        a = a.get(n..).unwrap_or(&[]);
        b = Some(&up[n..]);
    }
    loop {
        let da = a.first().copied().unwrap_or(0);
        let db = b.map_or(BASE, |b| b.first().copied().unwrap_or(BASE));
        if db - da > 1 {
            out.push((da + db) / 2);
            return out;
        }
        if let Some(up) = b
            && up.len() > 1
        {
            out.push(up[0]);
            return out;
        }
        out.push(da);
        a = a.get(1..).unwrap_or(&[]);
        b = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn k(s: &str) -> OrderKey {
        OrderKey(s.to_string())
    }

    #[test]
    fn between_open_ends() {
        let key = OrderKey::between(None, None).unwrap();
        assert_eq!(key.0, "V");
        assert!(OrderKey::between(None, Some(&key)).unwrap() < key);
        assert!(OrderKey::between(Some(&key), None).unwrap() > key);
    }

    #[test]
    fn between_adjacent_digits() {
        let (a, b) = (k("1"), k("2"));
        let m = OrderKey::between(Some(&a), Some(&b)).unwrap();
        assert!(a < m && m < b);
    }

    #[test]
    fn between_prefix_keys() {
        let (a, b) = (k("1"), k("105"));
        let m = OrderKey::between(Some(&a), Some(&b)).unwrap();
        assert!(a < m && m < b);
        assert!(!m.0.ends_with('0'));
    }

    #[test]
    fn rejects_invalid_input() {
        assert_eq!(OrderKey::between(Some(&k("5")), Some(&k("5"))), None);
        assert_eq!(OrderKey::between(Some(&k("6")), Some(&k("5"))), None);
        assert_eq!(OrderKey::between(Some(&k("50")), None), None);
        assert_eq!(OrderKey::between(Some(&k("5!")), None), None);
    }

    #[test]
    fn repeated_inserts_stay_ordered() {
        let mut front = OrderKey::between(None, None).unwrap();
        let mut back = front.clone();
        let anchor = k("1");
        let mut after_anchor = k("2");
        for _ in 0..10_000 {
            let f = OrderKey::between(None, Some(&front)).unwrap();
            assert!(f < front);
            front = f;

            let bk = OrderKey::between(Some(&back), None).unwrap();
            assert!(bk > back);
            back = bk;

            // Insert directly after the same sibling every time.
            let mid = OrderKey::between(Some(&anchor), Some(&after_anchor)).unwrap();
            assert!(anchor < mid && mid < after_anchor);
            after_anchor = mid;
        }
        assert!(after_anchor.0.len() < 3_000);
        assert!(front.0.len() < 3_000 && back.0.len() < 3_000);
    }

    #[test]
    fn sequence_is_increasing() {
        let keys = OrderKey::sequence(200);
        let mut sorted = keys.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(keys, sorted);
    }

    const VALID_KEY: &str = "[0-9A-Za-z]{0,12}[1-9A-Za-z]";

    proptest! {
        #[test]
        fn between_is_strictly_between(a in VALID_KEY, b in VALID_KEY) {
            prop_assume!(a != b);
            let (lo, hi) = if a < b { (k(&a), k(&b)) } else { (k(&b), k(&a)) };
            let m = OrderKey::between(Some(&lo), Some(&hi)).unwrap();
            prop_assert!(lo < m && m < hi, "{lo:?} < {m:?} < {hi:?}");
            prop_assert!(!m.0.ends_with('0'));
        }

        #[test]
        fn sequence_is_sorted_and_unique(count in 0usize..=500) {
            let keys = OrderKey::sequence(count);
            prop_assert_eq!(keys.len(), count);
            prop_assert!(keys.windows(2).all(|w| w[0] < w[1]));
        }
    }
}
