//! The Tweaks page body below the generated rows: YouTube's home sections as a checklist and
//! SponsorBlock's ten categories, each with its colour swatch and a three-way choice.

use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibility, NSBox, NSBoxType, NSButton, NSColor, NSControlStateValueOff,
    NSControlStateValueOn, NSLayoutAttribute, NSPopUpButton, NSStackView, NSTextField,
    NSTitlePosition, NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onyx_tweaks::sites::HomeSection;
use onyx_tweaks::sponsorblock::Category;
use serde_json::Value;

use super::fn_target::FnTarget;
use crate::context::AppContext;

pub const HOME_SECTIONS_KEY: &str = "tweaks.youtube.hidden_home_sections";
pub const HASH_NOTE: &str = "Only the first four characters of a hash of the video ID are sent.";

pub const SECTIONS: [(HomeSection, &str, &str); 5] = [
    (HomeSection::Posts, "posts", "Posts"),
    (HomeSection::Playables, "playables", "Playables"),
    (HomeSection::OtherShelves, "otherShelves", "Other shelves"),
    (HomeSection::Surveys, "surveys", "Surveys"),
    (HomeSection::FilterChips, "filterChips", "Filter chips"),
];

pub const CHOICES: [(&str, &str); 3] = [
    ("auto", "Skip automatically"),
    ("manual", "Show a skip button"),
    ("disabled", "Do nothing"),
];

/// A SponsorBlock row: setting key, label, swatch colour.
pub struct CategoryRow {
    pub key: String,
    pub label: &'static str,
    pub color: &'static str,
}

pub fn category_rows() -> Vec<CategoryRow> {
    Category::ALL
        .iter()
        .map(|c| CategoryRow {
            key: format!("tweaks.sponsorblock.{}", c.as_str()),
            label: c.label(),
            color: c.color(),
        })
        .collect()
}

/// The keys this page draws itself (the generated rows skip them).
#[cfg(test)]
pub fn custom_keys() -> Vec<String> {
    let mut v = vec![HOME_SECTIONS_KEY.to_string()];
    v.extend(category_rows().into_iter().map(|r| r.key));
    v
}

/// Every `tweaks.*` and `boosts.*` key the Tweaks and Boosts pages show, once: the generated
/// rows plus [`custom_keys`].
#[cfg(test)]
pub fn page_keys(reg: &onyx_settings::Registry) -> Vec<String> {
    let mut keys: Vec<String> = [onyx_settings::Tab::Tweaks, onyx_settings::Tab::Boosts]
        .into_iter()
        .flat_map(|t| crate::features::settings_ui::model::visible_entries(reg, t))
        .map(|e| e.key.to_string())
        .collect();
    keys.extend(custom_keys());
    keys
}

/// The hidden-sections value after ticking or unticking `section`.
pub fn home_sections_value(current: &Value, section: &str, hidden: bool) -> Value {
    let mut list: Vec<String> = current
        .as_array()
        .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    list.retain(|s| s != section);
    if hidden {
        list.push(section.to_string());
    }
    Value::from(list)
}

fn heading(cx: &AppContext, text: &str) -> Retained<NSTextField> {
    let t = NSTextField::labelWithString(&NSString::from_str(text), cx.mtm);
    t.setFont(Some(&cx.typography.font(13.0, true)));
    t
}

fn note(cx: &AppContext, text: &str) -> Retained<NSTextField> {
    let n = NSTextField::wrappingLabelWithString(&NSString::from_str(text), cx.mtm);
    n.setFont(Some(&cx.typography.font(11.0, false)));
    n.setTextColor(Some(&NSColor::secondaryLabelColor()));
    n
}

fn swatch(cx: &AppContext, color: &str) -> Retained<NSBox> {
    let v = u32::from_str_radix(color.trim_start_matches('#'), 16).unwrap_or(0x808080);
    let c = |s: u32| f64::from((v >> s) & 0xff) / 255.0;
    let b = NSBox::new(cx.mtm);
    b.setBoxType(NSBoxType::Custom);
    b.setTitlePosition(NSTitlePosition::NoTitle);
    b.setBorderWidth(0.0);
    b.setCornerRadius(4.0);
    b.setFillColor(&NSColor::colorWithSRGBRed_green_blue_alpha(c(16), c(8), c(0), 1.0));
    b.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(14.0, 14.0)));
    b.widthAnchor().constraintEqualToConstant(14.0).setActive(true);
    b.heightAnchor().constraintEqualToConstant(14.0).setActive(true);
    // The colour is decoration; the row's label names the category.
    b.setAccessibilityElement(false);
    b
}

/// The body for the Tweaks tab. The target lives as long as the page, held by the closures'
/// owner (the views), so it is kept in a leaked-for-session box: the Settings window rebuilds
/// pages, and a rebuilt page makes its own.
pub fn body(cx: &AppContext) -> Retained<NSView> {
    let mtm = cx.mtm;
    let target = FnTarget::new(mtm);
    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setAlignment(NSLayoutAttribute::Leading);
    stack.setSpacing(8.0);
    stack.addArrangedSubview(&heading(cx, "YouTube home sections to hide"));
    let current = cx.settings.borrow().value_json(HOME_SECTIONS_KEY).unwrap_or_default();
    for (_, key, label) in SECTIONS {
        // SAFETY: a plain checkbox; the target is bound below.
        let b = unsafe { NSButton::checkboxWithTitle_target_action(&NSString::from_str(label), None, None, mtm) };
        b.setAccessibilityLabel(Some(&NSString::from_str(&format!("Hide {label} on YouTube home"))));
        let on = current.as_array().is_some_and(|a| a.iter().any(|v| v.as_str() == Some(key)));
        b.setState(if on { NSControlStateValueOn } else { NSControlStateValueOff });
        target.bind(&b, move |c| {
            let Some(cx) = crate::context::context() else { return };
            let now = cx.settings.borrow().value_json(HOME_SECTIONS_KEY).unwrap_or_default();
            let v = home_sections_value(&now, key, c.integerValue() == NSControlStateValueOn);
            crate::features::settings_ui::set(&cx, HOME_SECTIONS_KEY, v);
        });
        stack.addArrangedSubview(&b);
    }
    stack.setCustomSpacing_afterView(16.0, &stack.arrangedSubviews().objectAtIndex(SECTIONS.len()));
    stack.addArrangedSubview(&heading(cx, "SponsorBlock categories"));
    stack.addArrangedSubview(&note(cx, HASH_NOTE));
    for r in category_rows() {
        let row = NSStackView::new(mtm);
        row.setSpacing(8.0);
        row.addArrangedSubview(&swatch(cx, r.color));
        let l = NSTextField::labelWithString(&NSString::from_str(r.label), mtm);
        l.setFont(Some(&cx.typography.font(13.0, false)));
        row.addArrangedSubview(&l);
        let pop = NSPopUpButton::new(mtm);
        for (_, title) in CHOICES {
            pop.addItemWithTitle(&NSString::from_str(title));
        }
        let value = cx.settings.borrow().value_json(&r.key).and_then(|v| v.as_str().map(str::to_string));
        let index = CHOICES.iter().position(|(v, _)| Some(*v) == value.as_deref()).unwrap_or(0);
        pop.selectItemAtIndex(index as isize);
        pop.setAccessibilityLabel(Some(&NSString::from_str(&format!("{} action", r.label))));
        let key = r.key.clone();
        target.bind(&pop, move |c| {
            let Some(cx) = crate::context::context() else { return };
            let i = usize::try_from(c.integerValue()).unwrap_or(0).min(CHOICES.len() - 1);
            crate::features::settings_ui::set(&cx, &key, Value::from(CHOICES[i].0));
        });
        row.addArrangedSubview(&pop);
        stack.addArrangedSubview(&row);
    }
    // The target must outlive the page: AppKit holds controls' targets weakly.
    std::mem::forget(target);
    Retained::into_super(stack)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry() -> onyx_settings::Registry {
        let mut r = onyx_settings::Registry::default();
        onyx_tweaks::keys::register(&mut r);
        r
    }

    #[test]
    fn tweaks_page_lists_every_registered_tweak_key_once() {
        let r = registry();
        let shown = page_keys(&r);
        let mut seen = std::collections::HashSet::new();
        for k in &shown {
            assert!(seen.insert(k.clone()), "{k} listed twice");
        }
        for e in r.entries() {
            if e.key.starts_with("tweaks.") || e.key.starts_with("boosts.") {
                assert!(seen.contains(e.key), "{} is not on the page", e.key);
            }
        }
    }

    #[test]
    fn sponsorblock_rows_cover_all_ten_categories_with_default_options() {
        let rows = category_rows();
        assert_eq!(rows.len(), 10);
        let r = registry();
        for (row, c) in rows.iter().zip(Category::ALL) {
            let default = onyx_tweaks::sponsorblock::default_options()[c.as_str()];
            let want = match default {
                onyx_tweaks::sponsorblock::SkipOption::Auto => "auto",
                onyx_tweaks::sponsorblock::SkipOption::Manual => "manual",
                onyx_tweaks::sponsorblock::SkipOption::Disabled => "disabled",
            };
            assert_eq!(r.value_json(&row.key).unwrap(), want, "{}", row.key);
            assert!(row.color.starts_with('#'));
        }
    }

    #[test]
    fn home_sections_toggle_round_trips() {
        let v = home_sections_value(&Value::Null, "posts", true);
        assert_eq!(v, serde_json::json!(["posts"]));
        let v = home_sections_value(&v, "surveys", true);
        assert_eq!(v, serde_json::json!(["posts", "surveys"]));
        assert_eq!(home_sections_value(&v, "posts", false), serde_json::json!(["surveys"]));
        assert_eq!(home_sections_value(&v, "surveys", true), serde_json::json!(["posts", "surveys"]));
    }

    #[test]
    fn section_keys_match_the_crate() {
        for (s, key, _) in SECTIONS {
            let json = serde_json::to_value(s).unwrap();
            assert_eq!(json.as_str(), Some(key));
        }
    }
}
