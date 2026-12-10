//! The "Site settings…" sheet: camera, microphone, auto-play and the ad blocker for one site.

use block2::RcBlock;
use objc2::MainThreadOnly;
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAccessibility,
    NSAlert, NSAlertFirstButtonReturn, NSAlertSecondButtonReturn, NSButton, NSControlStateValueOff,
    NSControlStateValueOn, NSLayoutAttribute, NSPopUpButton, NSStackView, NSTextField,
    NSUserInterfaceLayoutOrientation, NSView, NSWindow,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use onyx_engine::Autoplay;
use onyx_security::permissions::Policy;

/// One site's settings, as the sheet shows them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SiteState {
    pub camera: Policy,
    pub microphone: Policy,
    pub autoplay: Autoplay,
    pub ad_blocking: bool,
    pub popups: bool,
    pub dark: bool,
    pub lighter: bool,
}

impl Default for SiteState {
    fn default() -> SiteState {
        SiteState {
            camera: Policy::Ask,
            microphone: Policy::Ask,
            autoplay: Autoplay::AllowAll,
            ad_blocking: true,
            popups: false,
            dark: false,
            lighter: false,
        }
    }
}

const POLICIES: [(Policy, &str); 3] = [
    (Policy::Ask, "Ask"),
    (Policy::Allow, "Allow"),
    (Policy::Block, "Block"),
];
const AUTOPLAYS: [(Autoplay, &str); 3] = [
    (Autoplay::AllowAll, "Allow all"),
    (Autoplay::StopMediaWithSound, "Stop media with sound"),
    (Autoplay::Never, "Never"),
];

fn index_of<T: PartialEq>(list: &[(T, &str)], v: T) -> isize {
    list.iter().position(|(x, _)| *x == v).unwrap_or(0) as isize
}

fn at<T: Copy>(list: &[(T, &str)], i: isize) -> T {
    list[usize::try_from(i).unwrap_or(0).min(list.len() - 1)].0
}

fn popup<T: Copy + PartialEq>(
    window: &NSWindow,
    list: &[(T, &str)],
    current: T,
    label: &str,
) -> Retained<NSPopUpButton> {
    let p = NSPopUpButton::initWithFrame_pullsDown(
        NSPopUpButton::alloc(window.mtm()),
        NSRect::new(NSPoint::ZERO, NSSize::new(200.0, 26.0)),
        false,
    );
    for (_, title) in list {
        p.addItemWithTitle(&NSString::from_str(title));
    }
    p.selectItemAtIndex(index_of(list, current));
    p.setAccessibilityLabel(Some(&NSString::from_str(label)));
    p
}

fn row(window: &NSWindow, label: &str, control: &NSView) -> Retained<NSStackView> {
    let mtm = window.mtm();
    let text = NSTextField::labelWithString(&NSString::from_str(label), mtm);
    text.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(110.0, 20.0)));
    let r = NSStackView::new(mtm);
    r.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    r.addArrangedSubview(&text);
    r.addArrangedSubview(control);
    r
}

/// Shows the sheet. "Done" applies the choices; "Reset" applies the defaults.
/// `reset_dark` is what Dark mode for websites does with no choice for this site.
pub fn present(window: &NSWindow, host: &str, current: SiteState, reset_dark: bool, apply: Box<dyn Fn(SiteState)>) {
    let mtm = window.mtm();
    let camera = popup(window, &POLICIES, current.camera, "Camera");
    let mic = popup(window, &POLICIES, current.microphone, "Microphone");
    let autoplay = popup(window, &AUTOPLAYS, current.autoplay, "Auto-play");
    let blocker_title = NSString::from_str("Ad blocker on this site");
    // SAFETY: a plain checkbox with no target; its state is read when the sheet closes.
    let blocker = unsafe { NSButton::checkboxWithTitle_target_action(&blocker_title, None, None, mtm) };
    blocker.setAccessibilityLabel(Some(&blocker_title));
    blocker.setState(if current.ad_blocking {
        NSControlStateValueOn
    } else {
        NSControlStateValueOff
    });

    let popups_title = NSString::from_str("Allow pop-ups on this site");
    // SAFETY: a plain checkbox with no target; its state is read when the sheet closes.
    let popups = unsafe { NSButton::checkboxWithTitle_target_action(&popups_title, None, None, mtm) };
    popups.setAccessibilityLabel(Some(&popups_title));
    popups.setState(if current.popups { NSControlStateValueOn } else { NSControlStateValueOff });

    let dark_title = NSString::from_str("Dark mode on this site");
    // SAFETY: a plain checkbox with no target; its state is read when the sheet closes.
    let dark = unsafe { NSButton::checkboxWithTitle_target_action(&dark_title, None, None, mtm) };
    dark.setAccessibilityLabel(Some(&dark_title));
    dark.setState(if current.dark { NSControlStateValueOn } else { NSControlStateValueOff });

    let lighter_title = NSString::from_str("Lighter mode for this site (scripts run slower)");
    // SAFETY: a plain checkbox with no target; its state is read when the sheet closes.
    let lighter = unsafe { NSButton::checkboxWithTitle_target_action(&lighter_title, None, None, mtm) };
    lighter.setAccessibilityLabel(Some(&lighter_title));
    lighter.setToolTip(Some(&NSString::from_str(
        "Uses much less memory by turning off WebKit's script compiler, WebAssembly, WebGL and some fonts. Best for articles and docs; leave it off for web apps. Applies when the page reloads.",
    )));
    lighter.setState(if current.lighter { NSControlStateValueOn } else { NSControlStateValueOff });

    let stack = NSStackView::new(mtm);
    stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    stack.setAlignment(NSLayoutAttribute::Leading);
    stack.setSpacing(8.0);
    stack.addArrangedSubview(&row(window, "Camera", &camera));
    stack.addArrangedSubview(&row(window, "Microphone", &mic));
    stack.addArrangedSubview(&row(window, "Auto-play", &autoplay));
    stack.addArrangedSubview(&blocker);
    stack.addArrangedSubview(&popups);
    stack.addArrangedSubview(&dark);
    stack.addArrangedSubview(&lighter);
    stack.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(330.0, 180.0)));

    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(&format!("Settings for {host}")));
    alert.addButtonWithTitle(&NSString::from_str("Done"));
    alert.addButtonWithTitle(&NSString::from_str("Reset"));
    alert.setAccessoryView(Some(&stack));
    let handler = RcBlock::new(move |response: isize| {
        if response == NSAlertFirstButtonReturn {
            apply(SiteState {
                camera: at(&POLICIES, camera.indexOfSelectedItem()),
                microphone: at(&POLICIES, mic.indexOfSelectedItem()),
                autoplay: at(&AUTOPLAYS, autoplay.indexOfSelectedItem()),
                ad_blocking: blocker.state() == NSControlStateValueOn,
                popups: popups.state() == NSControlStateValueOn,
                dark: dark.state() == NSControlStateValueOn,
                lighter: lighter.state() == NSControlStateValueOn,
            });
        } else if response == NSAlertSecondButtonReturn {
            apply(SiteState { dark: reset_dark, ..SiteState::default() });
        }
    });
    alert.beginSheetModalForWindow_completionHandler(window, Some(&handler));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_round_trips_through_popup_indexes() {
        for (p, _) in POLICIES {
            assert_eq!(at(&POLICIES, index_of(&POLICIES, p)), p);
        }
        for (a, _) in AUTOPLAYS {
            assert_eq!(at(&AUTOPLAYS, index_of(&AUTOPLAYS, a)), a);
        }
        // Out of range never panics.
        assert_eq!(at(&POLICIES, -1), Policy::Ask);
        assert_eq!(at(&POLICIES, 9), Policy::Block);
    }
}
