//! Modifier link clicks reach the app's link router before WebKit acts on them.

use objc2_app_kit::NSEventModifierFlags;
use objc2_web_kit::{WKNavigationAction, WKNavigationType, WKWebView};
use onyx_engine::link::{ClickMods, LinkClick, LinkDecision};

use crate::delegate::to_url;
use crate::menu::OnyxWebView;

pub(crate) fn mods(flags: NSEventModifierFlags) -> ClickMods {
    ClickMods {
        middle: false,
        cmd: flags.contains(NSEventModifierFlags::Command),
        opt: flags.contains(NSEventModifierFlags::Option),
        ctrl: flags.contains(NSEventModifierFlags::Control),
        shift: flags.contains(NSEventModifierFlags::Shift),
    }
}

/// Which clicks go to the router: a link activated in the main frame or with no target frame
/// (a new window), by the left or right button. Plain clicks go too, so the router can apply
/// the favourite rule.
pub(crate) fn routable(
    kind: WKNavigationType,
    main_or_new_frame: bool,
    button: isize,
    flags: NSEventModifierFlags,
) -> Option<ClickMods> {
    (kind == WKNavigationType::LinkActivated && main_or_new_frame && matches!(button, 0..=2)).then(
        || ClickMods {
            middle: button == 2,
            ..mods(flags)
        },
    )
}

/// Asks the web view's router about a link click. True means cancel the navigation.
pub(crate) fn route(web_view: &WKWebView, action: &WKNavigationAction) -> bool {
    let Some(router) = web_view
        .downcast_ref::<OnyxWebView>()
        .and_then(OnyxWebView::router)
    else {
        return false;
    };
    // SAFETY: property getters on a live navigation action, on the main thread.
    let (kind, main, button, flags, url, source) = unsafe {
        (
            action.navigationType(),
            action.targetFrame().is_none_or(|f| f.isMainFrame()),
            action.buttonNumber(),
            action.modifierFlags(),
            action.request().URL().and_then(|u| to_url(&u)),
            action
                .sourceFrame()
                .and_then(|f| f.request().URL())
                .and_then(|u| to_url(&u)),
        )
    };
    let (Some(mods), Some(url)) = (routable(kind, main, button, flags), url) else {
        return false;
    };
    router.route(&LinkClick { url, source, mods }) == LinkDecision::Handled
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_main_frame_link_clicks_route() {
        let opt = NSEventModifierFlags::Option;
        let link = WKNavigationType::LinkActivated;
        assert_eq!(
            routable(link, true, 0, opt),
            Some(ClickMods {
                opt: true,
                ..ClickMods::default()
            })
        );
        assert_eq!(
            routable(link, true, 0, NSEventModifierFlags::empty()),
            Some(ClickMods::default())
        );
        assert_eq!(routable(link, false, 0, opt), None, "subframe link");
        assert_eq!(
            routable(link, true, 2, NSEventModifierFlags::empty()),
            Some(ClickMods {
                middle: true,
                ..ClickMods::default()
            }),
            "middle button"
        );
        assert_eq!(routable(link, true, 3, opt), None, "other button");
        assert_eq!(
            routable(WKNavigationType::FormSubmitted, true, 0, opt),
            None
        );
        assert_eq!(routable(WKNavigationType::Other, true, 0, opt), None);
    }

    #[test]
    fn caps_lock_and_fn_are_not_modifiers() {
        let flags = NSEventModifierFlags::CapsLock
            | NSEventModifierFlags::Function
            | NSEventModifierFlags::Shift;
        assert_eq!(
            mods(flags),
            ClickMods {
                shift: true,
                ..ClickMods::default()
            }
        );
    }
}
