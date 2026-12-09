//! Which of the toolbar buttons show, and in what order (the Customize panel's editor).
//! `layout.toolbar_order` lists button ids first to last; `layout.toolbar_hidden` the hidden ones.

use objc2::rc::Retained;
use objc2_app_kit::{NSStackViewGravity, NSView};

use super::Sidebar;

/// (id, label) of the buttons Customize can show, hide and move, in their default order.
pub(crate) const EDITABLE: [(&str, &str); 8] = [
    ("back", "Back"),
    ("forward", "Forward"),
    ("reload", "Reload"),
    ("home", "Home"),
    ("downloads", "Downloads"),
    ("extensions", "Extensions"),
    ("share", "Share"),
    ("customize", "Customize"),
];

/// The editable id a feature's toolbar item id stands for.
pub(crate) fn editable_id(raw: &str) -> Option<&'static str> {
    let id = match raw {
        "downloads.indicator" => "downloads",
        "onyx.share" => "share",
        other => other,
    };
    EDITABLE.iter().map(|(e, _)| *e).find(|e| *e == id)
}

/// `order` made complete: its known ids once each, then the missing ones in default order.
pub(crate) fn resolve(order: &[String]) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for o in order {
        if let Some(e) = editable_id(o)
            && !out.contains(&e)
        {
            out.push(e);
        }
    }
    for (e, _) in EDITABLE {
        if !out.contains(&e) {
            out.push(e);
        }
    }
    out
}

impl Sidebar {
    fn toolbar_id_of(&self, v: &NSView) -> Option<&'static str> {
        if let Some((id, _)) = self
            .navs
            .borrow()
            .iter()
            .find(|(_, n)| std::ptr::eq(&**n, v))
        {
            return Some(id);
        }
        let items = self.items.borrow();
        let ids = self.item_ids.borrow();
        let i = items
            .iter()
            .position(|(w, _)| std::ptr::eq(&**w as &NSView, v))?;
        editable_id(ids.get(i)?)
    }

    /// The editable buttons in the row's order, with whether each is showing (self-test).
    pub(crate) fn toolbar_ids(&self) -> Vec<(&'static str, bool)> {
        self.top
            .arrangedSubviews()
            .iter()
            .filter_map(|v| self.toolbar_id_of(&v).map(|id| (id, !v.isHidden())))
            .collect()
    }

    /// Puts the buttons in `order` (the slots the editable ones hold are refilled in that order;
    /// the page-zoom, picture-in-picture and site buttons keep theirs) and hides `hidden`.
    pub(crate) fn apply_toolbar(&self, order: &[String], hidden: &[String]) {
        let hide: Vec<&'static str> = hidden.iter().filter_map(|h| editable_id(h)).collect();
        for (id, v) in self.navs.borrow().iter() {
            v.setHidden(hide.contains(id));
        }
        *self.user_hidden.borrow_mut() = hide;
        let all = self.top.arrangedSubviews();
        let mid: Vec<Retained<NSView>> = all.iter().collect();
        // The window buttons' room leads and "More" ends the row; only what is between moves.
        if mid.len() >= 3 && std::ptr::eq(&*mid[mid.len() - 1], &*self.more) {
            let inner = &mid[1..mid.len() - 1];
            let have: Vec<Retained<NSView>> = inner
                .iter()
                .filter(|v| self.toolbar_id_of(v).is_some())
                .cloned()
                .collect();
            let mut want: Vec<Retained<NSView>> = Vec::new();
            for id in resolve(order) {
                if let Some(v) = have.iter().find(|v| self.toolbar_id_of(v) == Some(id)) {
                    want.push(v.clone());
                }
            }
            let mut next = want.into_iter();
            let new: Vec<Retained<NSView>> = inner
                .iter()
                .map(|v| {
                    if self.toolbar_id_of(v).is_some() {
                        next.next().unwrap_or_else(|| v.clone())
                    } else {
                        v.clone()
                    }
                })
                .collect();
            if new
                .iter()
                .zip(inner)
                .any(|(a, b)| !std::ptr::eq(&**a, &**b))
            {
                let spacing: Vec<(Retained<NSView>, f64)> = inner
                    .iter()
                    .map(|v| (v.clone(), self.top.customSpacingAfterView(v)))
                    .collect();
                for v in inner {
                    self.top.removeView(v);
                }
                for (i, v) in new.iter().enumerate() {
                    self.top
                        .insertView_atIndex_inGravity(v, i, NSStackViewGravity::Trailing);
                    self.top.setVisibilityPriority_forView(1000.0, v);
                }
                for (v, s) in spacing {
                    if s < 100.0 && s != self.top.spacing() {
                        self.top.setCustomSpacing_afterView(s, &v);
                    }
                }
            }
        }
        self.refresh_overflow();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_is_completed_and_deduplicated() {
        assert_eq!(resolve(&[]).len(), 8);
        let r = resolve(&[
            "share".into(),
            "bogus".into(),
            "share".into(),
            "downloads.indicator".into(),
        ]);
        assert_eq!(&r[..2], ["share", "downloads"]);
        assert_eq!(r.len(), 8);
        assert_eq!(r[2], "back");
    }

    #[test]
    fn feature_ids_map_to_editable_ones() {
        assert_eq!(editable_id("onyx.share"), Some("share"));
        assert_eq!(editable_id("media.pip"), None);
    }
}
