//! The opening animation: the onyx stone over the window for about a second and a half while the
//! sidebar and the first page load behind it, then a fade to the browser. Off with
//! `ui.launch_intro`; never with the welcome tour, in tests, or in private windows.

use std::cell::RefCell;
use std::path::PathBuf;

use objc2_app_kit::NSAnimationContext;
use onyx_engine_webkit::local_page::LocalPage;

use crate::context::AppContext;

thread_local! {
    static PAGE: RefCell<Option<LocalPage>> = const { RefCell::new(None) };
}

/// How long the stone shows before the fade (ms), and the fade itself (s).
const SHOW_MS: u64 = 1200;
const FADE_S: f64 = 0.45;

/// The bundled page: `Contents/Resources/intro`, else the source tree's copy (a dev build).
fn intro_dir() -> PathBuf {
    let welcome = super::welcome::overlay::welcome_dir();
    welcome.parent().map_or(welcome.clone(), |p| p.join("intro"))
}

/// Whether to show it this launch.
pub fn wanted(cx: &AppContext) -> bool {
    !crate::data_dir_overridden()
        && !cx.controller.borrow().is_private()
        && cx
            .settings
            .borrow()
            .value_json("ui.launch_intro")
            .and_then(|v| v.as_bool())
            .unwrap_or(true)
        && intro_dir().join("index.html").is_file()
}

/// Lays the animation over `cx`'s window and takes it away after [`SHOW_MS`] with a fade.
pub fn show(cx: &AppContext) {
    if PAGE.with(|p| p.borrow().is_some()) {
        return;
    }
    let page = LocalPage::new(cx.mtm, intro_dir(), "intro", Box::new(|_| {}));
    super::welcome::overlay::attach(&page, &cx.window);
    page.load("index.html");
    PAGE.with(|p| *p.borrow_mut() = Some(page));
    crate::later(SHOW_MS, fade_out);
}

/// Takes the animation away at once (a key was pressed) and gives the page the keyboard, so the
/// key that ended it still reaches the page. Does nothing when no animation shows.
pub fn dismiss() {
    let Some(page) = PAGE.with(|p| p.borrow_mut().take()) else {
        return;
    };
    let window = page.view().window();
    page.destroy();
    if let Some(b) = crate::features::window::normal()
        && window.is_some_and(|w| w == b.window)
        && let Some(p) = b.shown_page()
    {
        b.window.makeFirstResponder(Some(&p.ns_view()));
    }
}

fn fade_out() {
    let Some(view) = PAGE.with(|p| p.borrow().as_ref().map(LocalPage::view)) else {
        return;
    };
    // The window closed (or the page never got one): no fade can finish, so clean up now.
    if view.window().is_none() {
        if let Some(page) = PAGE.with(|p| p.borrow_mut().take()) {
            page.destroy();
        }
        return;
    }
    let done = block2::RcBlock::new(|| {
        if let Some(page) = PAGE.with(|p| p.borrow_mut().take()) {
            let window = page.view().window();
            page.destroy();
            // The page under the intro gets the keyboard back.
            if let Some(b) = crate::features::window::normal()
                && window.is_some_and(|w| w == b.window)
                && let Some(p) = b.shown_page()
            {
                b.window.makeFirstResponder(Some(&p.ns_view()));
            }
        }
    });
    NSAnimationContext::runAnimationGroup_completionHandler(
        &block2::RcBlock::new(move |ctx: std::ptr::NonNull<NSAnimationContext>| {
            // SAFETY: AppKit passes a live context for the group.
            unsafe { ctx.as_ref() }.setDuration(FADE_S);
            use objc2_app_kit::NSAnimatablePropertyContainer;
            view.animator().setAlphaValue(0.0);
        }),
        Some(&done),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_intro_page_ships_with_the_source() {
        assert!(intro_dir().join("index.html").is_file(), "{}", intro_dir().display());
    }
}
