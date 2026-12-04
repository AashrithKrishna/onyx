//! The toolbar indicator: a download glyph with a progress ring and a count, shown while
//! something runs or finished unseen.

use onyx_downloads::list::DownloadList;

#[derive(Debug, Clone, PartialEq)]
pub struct IndicatorModel {
    pub visible: bool,
    /// `None`: an indeterminate spinner (or no ring when nothing runs).
    pub fraction: Option<f64>,
    pub running: usize,
    pub count: usize,
    /// What VoiceOver reads after "Downloads".
    pub value: String,
}

pub fn value_text(running: usize, unseen: usize, fraction: Option<f64>) -> String {
    let plural = |n: usize| if n == 1 { "download" } else { "downloads" };
    if running > 0 {
        let base = format!("{running} {}", plural(running));
        return match fraction {
            Some(f) => format!("{base}, {} percent", (f * 100.0).round() as u32),
            None => base,
        };
    }
    format!("{unseen} {} finished", plural(unseen))
}

pub fn model(list: &DownloadList, unseen: usize) -> IndicatorModel {
    let running = list.active();
    let visible = running > 0 || unseen > 0;
    IndicatorModel {
        visible,
        fraction: list.fraction(),
        running,
        count: if running > 0 { running } else { unseen },
        value: if visible { value_text(running, unseen, list.fraction()) } else { String::new() },
    }
}

// MARK: - The view

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibility, NSButton, NSImage, NSProgressIndicator, NSProgressIndicatorStyle, NSStackView,
    NSUserInterfaceLayoutOrientation,
};
use objc2_foundation::NSString;

use crate::features::boosts::fn_target::FnTarget;

pub struct Indicator {
    pub view: Retained<NSStackView>,
    pub button: Retained<NSButton>,
    ring: Retained<NSProgressIndicator>,
    pub window: u64,
    _target: Retained<FnTarget>,
}

impl Indicator {
    pub fn new(mtm: MainThreadMarker, window: u64, on_click: impl Fn() + 'static) -> Indicator {
        let target = FnTarget::new(mtm);
        let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str("arrow.down.circle"),
            Some(&NSString::from_str("Downloads")),
        );
        // SAFETY: a plain push button; the target is bound below.
        let button = unsafe {
            match &image {
                Some(i) => NSButton::buttonWithImage_target_action(i, None, None, mtm),
                None => NSButton::buttonWithTitle_target_action(&NSString::from_str("Downloads"), None, None, mtm),
            }
        };
        button.setBordered(false);
        button.setImagePosition(objc2_app_kit::NSCellImagePosition::ImageLeft);
        button.setAccessibilityLabel(Some(&NSString::from_str("Downloads")));
        button.setToolTip(Some(&NSString::from_str("Downloads")));
        target.bind(&button, move |_| on_click());
        let ring = NSProgressIndicator::new(mtm);
        ring.setStyle(NSProgressIndicatorStyle::Spinning);
        ring.setControlSize(objc2_app_kit::NSControlSize::Small);
        ring.setMinValue(0.0);
        ring.setMaxValue(1.0);
        ring.setHidden(true);
        // The button carries the label and the value; the ring is decoration.
        ring.setAccessibilityElement(false);
        let view = NSStackView::new(mtm);
        view.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        view.setSpacing(2.0);
        view.addArrangedSubview(&ring);
        view.addArrangedSubview(&button);
        view.setHidden(true);
        Indicator { view, button, ring, window, _target: target }
    }

    pub fn apply(&self, m: &IndicatorModel) {
        self.view.setHidden(!m.visible);
        if !m.visible {
            // SAFETY: stopping a spinner on the main thread.
            unsafe { self.ring.stopAnimation(None) };
            return;
        }
        let title = if m.count > 0 { m.count.to_string() } else { String::new() };
        self.button.setTitle(&NSString::from_str(&title));
        // SAFETY: a plain string as the accessibility value of a button.
        unsafe { self.button.setAccessibilityValue(Some(&NSString::from_str(&m.value))) };
        if m.running == 0 {
            self.ring.setHidden(true);
            // SAFETY: stopping a spinner on the main thread.
            unsafe { self.ring.stopAnimation(None) };
            return;
        }
        self.ring.setHidden(false);
        match m.fraction {
            Some(f) => {
                // SAFETY: stopping a spinner on the main thread.
            unsafe { self.ring.stopAnimation(None) };
                self.ring.setIndeterminate(false);
                self.ring.setDoubleValue(f);
            }
            None => {
                self.ring.setIndeterminate(true);
                // SAFETY: starting a spinner on the main thread.
                unsafe { self.ring.startAnimation(None) };
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use url::Url;

    fn list_with(progress: &[(u64, Option<u64>)]) -> DownloadList {
        let mut l = DownloadList::new(50);
        for (n, (got, total)) in progress.iter().enumerate() {
            let id = l.start(Url::parse("https://a.test/f").unwrap(), "f", false, n as f64);
            l.progress(id, *got, *total, 1.0);
        }
        l
    }

    #[test]
    fn indicator_value_text_for_one_and_many() {
        assert_eq!(value_text(1, 0, Some(0.45)), "1 download, 45 percent");
        assert_eq!(value_text(2, 0, Some(0.45)), "2 downloads, 45 percent");
        assert_eq!(value_text(2, 0, None), "2 downloads");
        assert_eq!(value_text(0, 1, None), "1 download finished");
        assert_eq!(value_text(0, 3, None), "3 downloads finished");
    }

    #[test]
    fn indicator_hidden_when_nothing_to_show_and_shown_when_unseen_finished() {
        let l = DownloadList::new(5);
        assert!(!model(&l, 0).visible);
        assert!(model(&l, 1).visible, "a finished download nobody has looked at yet");
        let running = list_with(&[(10, Some(100))]);
        let m = model(&running, 0);
        assert!(m.visible && m.running == 1 && m.fraction == Some(0.1));
        assert_eq!(m.value, "1 download, 10 percent");
        // Unknown size: a spinner, not a ring.
        assert_eq!(model(&list_with(&[(10, None)]), 0).fraction, None);
    }
}
