//! A download as a row: its text, its actions, and the popover that lists them. The model is
//! pure; the views are AppKit.

use onyx_downloads::list::{Item, State};

/// What the row needs to know besides the item.
#[derive(Debug, Clone, Copy, Default)]
pub struct RowCtx {
    /// The file is on disk now.
    pub exists: bool,
    /// The person moved it to the Trash from here.
    pub trashed: bool,
    /// A dangerous type that finished: Keep or Delete first.
    pub needs_check: bool,
    pub eta: Option<f64>,
    /// Bytes per second lately.
    pub speed: Option<f64>,
}

/// "3.1 MB": decimal units, one decimal under ten.
pub fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} bytes");
    }
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1000.0 && u < UNITS.len() - 1 {
        v /= 1000.0;
        u += 1;
    }
    if v < 10.0 {
        format!("{v:.1} {}", UNITS[u])
    } else {
        format!("{v:.0} {}", UNITS[u])
    }
}

/// "3.1 of 12 MB": the unit once when both sides share it.
pub fn progress_text(received: u64, total: u64) -> String {
    let (r, t) = (size_text(received), size_text(total));
    match (r.split_once(' '), t.split_once(' ')) {
        (Some((rn, ru)), Some((_, tu))) if ru == tu => format!("{rn} of {t}"),
        _ => format!("{r} of {t}"),
    }
}

pub fn eta_text(secs: f64) -> String {
    if !secs.is_finite() || secs < 5.0 {
        return "A few seconds left".into();
    }
    let s = secs.round() as u64;
    let (n, unit) = match s {
        0..=89 => (s, "second"),
        90..=5399 => ((s as f64 / 60.0).round() as u64, "minute"),
        _ => ((s as f64 / 3600.0).round() as u64, "hour"),
    };
    format!("{n} {unit}{} left", if n == 1 { "" } else { "s" })
}

pub fn state_text(i: &Item, ctx: &RowCtx) -> String {
    if ctx.trashed {
        return "Moved to Trash".into();
    }
    match &i.state {
        State::Waiting => "Starting".into(),
        State::Running | State::Paused => {
            // "3.1 of 12 MB · 1.2 MB/s · 40 seconds left"
            let mut parts = vec![match i.total {
                Some(total) => progress_text(i.received, total),
                None => size_text(i.received),
            }];
            if let Some(speed) = ctx.speed.filter(|s| *s >= 1.0) {
                parts.push(format!("{}/s", size_text(speed as u64)));
            }
            if let Some(eta) = ctx.eta {
                parts.push(eta_text(eta));
            }
            parts.join(" \u{b7} ")
        }
        State::Done if ctx.needs_check => "Needs a check".into(),
        State::Done if !ctx.exists => "The file is gone.".into(),
        State::Done => {
            // Name is the row's title; this line gives the size and the folder it went to.
            let folder = i
                .path
                .as_deref()
                .and_then(|p| p.parent())
                .and_then(|d| d.file_name())
                .map(|n| format!(", in {}", n.to_string_lossy()))
                .unwrap_or_default();
            format!("Done, {}{folder}", size_text(i.received))
        }
        State::Failed(why) => format!("Failed: {why}"),
        State::Cancelled => "Cancelled".into(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Cancel,
    Open,
    ShowInFinder,
    QuickLook,
    MoveToTrash,
    CopyLink,
    Remove,
    /// A dangerous file the person looked at and wants.
    Keep,
    /// A dangerous file the person does not want: to the Trash.
    Delete,
    TryAgain,
}

impl Action {
    pub fn title(self) -> &'static str {
        match self {
            Action::Cancel => "Cancel",
            Action::Open => "Open",
            Action::ShowInFinder => "Show in Finder",
            Action::QuickLook => "Quick Look",
            Action::MoveToTrash => "Move to Trash",
            Action::CopyLink => "Copy link",
            Action::Remove => "Remove from list",
            Action::Keep => "Keep",
            Action::Delete => "Delete",
            Action::TryAgain => "Try again",
        }
    }
}

/// The actions a row offers. There is no pause or resume: WebKit cannot resume a stopped
/// download reliably, so a stopped one offers "Try again" instead.
pub fn actions(i: &Item, ctx: &RowCtx) -> Vec<Action> {
    use Action::*;
    if ctx.trashed {
        return vec![CopyLink, Remove];
    }
    match &i.state {
        State::Waiting | State::Running | State::Paused => vec![Cancel, CopyLink],
        State::Done if ctx.needs_check && ctx.exists => vec![Keep, Delete],
        State::Done if ctx.exists => vec![Open, ShowInFinder, QuickLook, MoveToTrash, CopyLink, Remove],
        State::Done => vec![CopyLink, Remove],
        State::Failed(_) | State::Cancelled => vec![TryAgain, CopyLink, Remove],
    }
}

// MARK: - Views

use std::path::Path;

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibility, NSButton, NSColor, NSImage, NSImageView, NSLayoutAttribute,
    NSLayoutConstraintOrientation, NSProgressIndicator, NSProgressIndicatorStyle, NSStackView,
    NSTextField, NSUserInterfaceLayoutOrientation, NSView, NSWorkspace,
};
use objc2_foundation::NSString;
use uuid::Uuid;

use crate::features::boosts::fn_target::FnTarget;

fn file_icon(mtm: MainThreadMarker, path: Option<&Path>, exists: bool) -> Retained<NSImageView> {
    let image: Option<Retained<NSImage>> = match path {
        Some(p) if exists => Some(NSWorkspace::sharedWorkspace().iconForFile(&NSString::from_str(&p.to_string_lossy()))),
        _ => NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str("doc"), None),
    };
    let v = match image {
        Some(i) => NSImageView::imageViewWithImage(&i, mtm),
        None => NSImageView::new(mtm),
    };
    v.setAccessibilityElement(false);
    v.widthAnchor().constraintEqualToConstant(32.0).setActive(true);
    v.heightAnchor().constraintEqualToConstant(32.0).setActive(true);
    v
}

impl Action {
    /// The SF Symbol of the action's icon button.
    fn symbol(self) -> &'static str {
        match self {
            Action::Cancel => "xmark.circle",
            Action::Open => "arrow.up.forward.app",
            Action::ShowInFinder => "magnifyingglass.circle",
            Action::QuickLook => "eye",
            Action::MoveToTrash | Action::Delete => "trash",
            Action::CopyLink => "link",
            Action::Remove => "xmark",
            Action::Keep => "checkmark",
            Action::TryAgain => "arrow.clockwise",
        }
    }
}

fn label(mtm: MainThreadMarker, text: &str, size: onyx_core::fonts::Text, secondary: bool) -> Retained<NSTextField> {
    let t = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    t.setFont(Some(&crate::context::Typography.font(size, onyx_core::fonts::Weight::Regular)));
    if secondary {
        t.setTextColor(Some(&NSColor::secondaryLabelColor()));
    }
    t.setAlignment(objc2_app_kit::NSTextAlignment::Left);
    t.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
    t.setContentCompressionResistancePriority_forOrientation(250.0, NSLayoutConstraintOrientation::Horizontal);
    t
}

/// A row's views: kept so a progress event changes them in place.
pub struct RowViews {
    pub view: Retained<NSView>,
    state: Retained<NSTextField>,
    bar: Option<Retained<NSProgressIndicator>>,
}

#[derive(PartialEq, Debug)]
enum BarKind {
    None,
    Known,
    Unknown,
}

fn bar_kind(item: &Item) -> BarKind {
    match (&item.state, item.total) {
        (State::Running | State::Waiting, Some(t)) if t > 0 => BarKind::Known,
        (State::Running | State::Waiting, _) => BarKind::Unknown,
        _ => BarKind::None,
    }
}

/// What gives a row its shape: its buttons, its bar and its icon. A change rebuilds the row;
/// anything else (the numbers) updates it in place.
pub fn row_key(item: &Item, ctx: &RowCtx) -> String {
    format!(
        "{:?}|{:?}|{}|{}|{}",
        actions(item, ctx),
        bar_kind(item),
        ctx.exists,
        item.path.is_some(),
        item.name
    )
}

impl RowViews {
    /// Sets the text and the bar from the item's numbers.
    pub fn update(&self, item: &Item, ctx: &RowCtx) {
        let text = state_text(item, ctx);
        if self.state.stringValue().to_string() != text {
            self.state.setStringValue(&NSString::from_str(&text));
            self.view
                .setAccessibilityLabel(Some(&NSString::from_str(&format!("{}, {}", item.name, text))));
        }
        if let (Some(bar), Some(t)) = (&self.bar, item.total.filter(|t| *t > 0)) {
            bar.setMaxValue(t as f64);
            bar.setDoubleValue(item.received as f64);
        }
    }
}

/// One row: icon, name, state text and a progress bar while it runs, and a button per action.
pub fn row_view(
    mtm: MainThreadMarker,
    target: &FnTarget,
    item: &Item,
    ctx: &RowCtx,
    on_action: impl Fn(Action, Uuid) + Clone + 'static,
) -> RowViews {
    let text = state_text(item, ctx);
    let line = NSStackView::new(mtm);
    line.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    line.setSpacing(10.0);
    line.setAlignment(NSLayoutAttribute::CenterY);
    line.addArrangedSubview(&file_icon(mtm, item.path.as_deref(), ctx.exists));

    let col = NSStackView::new(mtm);
    col.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    col.setAlignment(NSLayoutAttribute::Leading);
    col.setSpacing(3.0);
    col.setContentHuggingPriority_forOrientation(1.0, NSLayoutConstraintOrientation::Horizontal);
    let name = label(mtm, &item.name, onyx_core::fonts::Text::Body, false);
    name.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingMiddle);
    let state = label(mtm, &text, onyx_core::fonts::Text::Caption, true);
    col.addArrangedSubview(&name);
    col.addArrangedSubview(&state);
    let mut bar_out = None;
    match bar_kind(item) {
        BarKind::None => {}
        kind => {
            let bar = NSProgressIndicator::new(mtm);
            bar.setStyle(NSProgressIndicatorStyle::Bar);
            if kind == BarKind::Known {
                bar.setIndeterminate(false);
                bar.setMinValue(0.0);
                bar.setMaxValue(item.total.unwrap_or(1) as f64);
                bar.setDoubleValue(item.received as f64);
            } else {
                bar.setIndeterminate(true);
                // SAFETY: starting a spinner on the main thread.
                unsafe { bar.startAnimation(None) };
            }
            bar.setControlSize(objc2_app_kit::NSControlSize::Small);
            bar.setAccessibilityLabel(Some(&NSString::from_str(&format!("{} progress", item.name))));
            col.addArrangedSubview(&bar);
            bar.widthAnchor().constraintEqualToAnchor(&col.widthAnchor()).setActive(true);
            bar_out = Some(bar);
        }
    }
    line.addArrangedSubview(&col);
    let buttons = NSStackView::new(mtm);
    buttons.setSpacing(2.0);
    buttons.setContentHuggingPriority_forOrientation(760.0, NSLayoutConstraintOrientation::Horizontal);
    buttons.setContentCompressionResistancePriority_forOrientation(760.0, NSLayoutConstraintOrientation::Horizontal);
    for a in actions(item, ctx) {
        let b = if matches!(a, Action::Keep | Action::Delete) {
            // The two a dangerous file asks for stay words.
            // SAFETY: a plain push button; the target is bound below.
            let b = unsafe { NSButton::buttonWithTitle_target_action(&NSString::from_str(a.title()), None, None, mtm) };
            b.setControlSize(objc2_app_kit::NSControlSize::Small);
            b
        } else {
            let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str(a.symbol()),
                Some(&NSString::from_str(a.title())),
            );
            // SAFETY: a plain button; the target is bound below.
            let b = unsafe {
                match &image {
                    Some(i) => NSButton::buttonWithImage_target_action(i, None, None, mtm),
                    None => NSButton::buttonWithTitle_target_action(&NSString::from_str(a.title()), None, None, mtm),
                }
            };
            b.setBordered(false);
            b.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
            for anchor in [b.widthAnchor(), b.heightAnchor()] {
                anchor.constraintEqualToConstant(22.0).setActive(true);
            }
            b
        };
        b.setToolTip(Some(&NSString::from_str(a.title())));
        b.setAccessibilityLabel(Some(&NSString::from_str(&format!("{} {}", a.title(), item.name))));
        let (id, f) = (item.id, on_action.clone());
        target.bind(&b, move |_| f(a, id));
        buttons.addArrangedSubview(&b);
    }
    line.addArrangedSubview(&buttons);
    // VoiceOver reads the row as one: name, then the state.
    let view: Retained<NSView> = Retained::into_super(line);
    view.setAccessibilityLabel(Some(&NSString::from_str(&format!("{}, {}", item.name, text))));
    RowViews { view, state, bar: bar_out }
}

#[cfg(test)]
mod tests {
    use super::*;
    use url::Url;
    use uuid::Uuid;

    fn item(state: State, received: u64, total: Option<u64>) -> Item {
        Item {
            id: Uuid::new_v4(),
            url: Url::parse("https://example.com/a.zip").unwrap(),
            name: "a.zip".into(),
            path: Some("/tmp/a.zip".into()),
            received,
            total,
            state,
            started: 0.0,
            finished: None,
            private: false,
            quarantined: None,
        }
    }

    fn ctx() -> RowCtx {
        RowCtx { exists: true, ..RowCtx::default() }
    }

    #[test]
    fn row_state_text_variants() {
        let running = item(State::Running, 3_100_000, Some(12_000_000));
        let c = RowCtx { eta: Some(40.0), ..ctx() };
        assert_eq!(state_text(&running, &c), "3.1 of 12 MB \u{b7} 40 seconds left");
        let fast = RowCtx { speed: Some(1_200_000.0), ..c };
        assert_eq!(state_text(&running, &fast), "3.1 of 12 MB \u{b7} 1.2 MB/s \u{b7} 40 seconds left");
        let unknown = item(State::Running, 3_100_000, None);
        assert_eq!(state_text(&unknown, &ctx()), "3.1 MB");
        assert_eq!(state_text(&item(State::Waiting, 0, None), &ctx()), "Starting");
        assert_eq!(state_text(&item(State::Done, 5, Some(5)), &ctx()), "Done, 5 bytes, in tmp");
        assert_eq!(
            state_text(&item(State::Failed("disk full".into()), 0, None), &ctx()),
            "Failed: disk full"
        );
        assert_eq!(state_text(&item(State::Cancelled, 0, None), &ctx()), "Cancelled");
        let check = RowCtx { needs_check: true, ..ctx() };
        assert_eq!(state_text(&item(State::Done, 5, Some(5)), &check), "Needs a check");
        let trashed = RowCtx { trashed: true, ..ctx() };
        assert_eq!(state_text(&item(State::Done, 5, Some(5)), &trashed), "Moved to Trash");
        let gone = RowCtx { exists: false, ..ctx() };
        assert_eq!(state_text(&item(State::Done, 5, Some(5)), &gone), "The file is gone.");
    }

    #[test]
    fn sizes_and_etas_read_naturally() {
        assert_eq!(size_text(512), "512 bytes");
        assert_eq!(size_text(1_500), "1.5 KB");
        assert_eq!(size_text(25_000_000), "25 MB");
        assert_eq!(progress_text(900_000, 12_000_000), "900 KB of 12 MB");
        assert_eq!(progress_text(3_100_000, 12_000_000), "3.1 of 12 MB");
        assert_eq!(eta_text(1.0), "A few seconds left");
        assert_eq!(eta_text(40.0), "40 seconds left");
        assert_eq!(eta_text(120.0), "2 minutes left");
        assert_eq!(eta_text(3600.0 * 2.0), "2 hours left");
        assert_eq!(eta_text(f64::NAN), "A few seconds left");
    }

    #[test]
    fn pause_not_offered() {
        for s in [
            State::Waiting,
            State::Running,
            State::Done,
            State::Cancelled,
            State::Failed("x".into()),
        ] {
            for c in [ctx(), RowCtx { exists: false, ..ctx() }, RowCtx { needs_check: true, ..ctx() }] {
                for a in actions(&item(s.clone(), 1, Some(2)), &c) {
                    assert!(!a.title().contains("Pause") && !a.title().contains("Resume"));
                }
            }
        }
        // A stopped download is retried, not resumed.
        assert!(actions(&item(State::Cancelled, 0, None), &ctx()).contains(&Action::TryAgain));
    }

    #[test]
    fn dangerous_item_shows_keep_and_delete_only() {
        let c = RowCtx { needs_check: true, ..ctx() };
        assert_eq!(actions(&item(State::Done, 1, Some(1)), &c), [Action::Keep, Action::Delete]);
    }

    #[test]
    fn trash_action_marks_record_and_disables_file_actions() {
        let c = RowCtx { trashed: true, ..ctx() };
        let a = actions(&item(State::Done, 1, Some(1)), &c);
        assert_eq!(a, [Action::CopyLink, Action::Remove]);
    }

    #[test]
    fn missing_file_disables_open_and_preview() {
        let c = RowCtx { exists: false, ..ctx() };
        let a = actions(&item(State::Done, 1, Some(1)), &c);
        assert!(!a.contains(&Action::Open) && !a.contains(&Action::QuickLook));
        assert!(!a.contains(&Action::ShowInFinder) && !a.contains(&Action::MoveToTrash));
        assert!(a.contains(&Action::Remove));
    }

    #[test]
    fn a_running_item_can_be_cancelled() {
        assert_eq!(
            actions(&item(State::Running, 1, Some(10)), &ctx()),
            [Action::Cancel, Action::CopyLink]
        );
    }
}
