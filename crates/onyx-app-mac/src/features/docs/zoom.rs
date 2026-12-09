//! The toolbar's zoom menu: the page's magnification (50 to 200 percent, or fit to the window).

use crate::features::docs::editor::{Editor, PAGE_WIDTH};

/// Menu entries: the label and the magnification (0 means fit the window).
pub const LEVELS: [(&str, f64); 8] =
    [("50%", 0.5), ("75%", 0.75), ("90%", 0.9), ("100%", 1.0), ("125%", 1.25), ("150%", 1.5), ("200%", 2.0), ("Fit", 0.0)];

/// The page's width plus the grey gutter either side.
const FIT_WIDTH: f64 = PAGE_WIDTH + 56.0;

/// The magnification that fits the page in `visible` points of width.
pub fn fit_level(visible: f64) -> f64 {
    (visible / FIT_WIDTH).clamp(0.5, 2.0)
}

/// Applies entry `index` of [`LEVELS`] to the editor.
pub fn apply(ed: &Editor, index: usize) {
    let Some(&(_, level)) = LEVELS.get(index) else { return };
    let z = if level == 0.0 { fit_level(ed.scroll.contentSize().width / ed.scroll.magnification().max(0.1)) } else { level };
    ed.scroll.setAllowsMagnification(true);
    ed.scroll.setMinMagnification(0.5);
    ed.scroll.setMaxMagnification(2.0);
    ed.scroll.setMagnification(z);
    // The editor lays the page out for the unmagnified width: re-centre it in what shows now.
    if let Some(doc) = ed.scroll.documentView() {
        let mut f = doc.frame();
        f.size.width = ed.scroll.contentView().bounds().size.width.max(ed.text.frame().size.width + 56.0);
        doc.setFrame(f);
        let mut t = ed.text.frame();
        t.origin.x = ((f.size.width - t.size.width) / 2.0).floor();
        ed.text.setFrame(t);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_is_clamped() {
        assert_eq!(fit_level(10_000.0), 2.0);
        assert_eq!(fit_level(100.0), 0.5);
        assert!((fit_level(FIT_WIDTH) - 1.0).abs() < 1e-9);
    }
}
