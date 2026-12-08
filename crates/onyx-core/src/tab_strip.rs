//! The horizontal tab strip's geometry, as pure functions the window draws.

/// Width of a pinned tab (an icon only).
pub const PINNED_W: f64 = 36.0;
/// The narrowest and widest a loose tab gets; below the narrowest the strip scrolls.
pub const MIN_W: f64 = 110.0;
pub const MAX_W: f64 = 220.0;
/// Space between tabs, and before the first.
pub const GAP: f64 = 2.0;

/// The width of each loose tab when `loose` of them (and `pinned` compact ones) share `avail`.
pub fn loose_width(avail: f64, pinned: usize, loose: usize) -> f64 {
    if loose == 0 {
        return MAX_W;
    }
    let taken = GAP + pinned as f64 * (PINNED_W + GAP) + loose as f64 * GAP;
    ((avail - taken) / loose as f64).clamp(MIN_W, MAX_W)
}

/// The left edge of each tab of the given widths, in order.
pub fn lefts(widths: &[f64]) -> Vec<f64> {
    let mut x = GAP;
    widths
        .iter()
        .map(|w| {
            let at = x;
            x += w + GAP;
            at
        })
        .collect()
}

/// How far the tabs of these widths reach.
pub fn total(widths: &[f64]) -> f64 {
    widths.iter().map(|w| w + GAP).sum::<f64>() + GAP
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_shrink_to_the_minimum_then_the_strip_scrolls() {
        assert_eq!(loose_width(2000.0, 0, 2), MAX_W);
        let w = loose_width(600.0, 0, 3);
        assert!((MIN_W..MAX_W).contains(&w));
        assert_eq!(loose_width(600.0, 0, 30), MIN_W);
        let widths = vec![MIN_W; 30];
        assert!(total(&widths) > 600.0);
        // Pinned tabs take their share first.
        assert!(loose_width(600.0, 4, 3) < loose_width(600.0, 0, 3));
    }

    #[test]
    fn lefts_step_by_width_and_gap() {
        assert_eq!(lefts(&[10.0, 20.0, 30.0]), vec![2.0, 14.0, 36.0]);
        assert_eq!(total(&[10.0, 20.0, 30.0]), 68.0);
    }
}
