//! The editor's live preview: the real [`Backdrop`] (gradient, texture, background image) with
//! a miniature of the window drawn over it by the same look code the window uses: tone colours,
//! scrim, row height and radius, the command bar's tint and ink, and the toast's style.

use std::cell::RefCell;
use onyx_core::fonts::{Text, Weight};

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSAppearanceCustomization, NSAutoresizingMaskOptions, NSBezierPath,
    NSBitmapImageFileType, NSColor, NSFont, NSFontAttributeName, NSForegroundColorAttributeName,
    NSGradient, NSStringDrawing, NSView,
};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};
use onyx_core::fonts::Role;
use onyx_core::theme::SpaceTheme;
use onyx_core::theme::contrast::WCAG_AA;
use onyx_core::theme::gradient::Resolved;

use crate::context::{AppContext, Typography};
use crate::features::window::look::Backdrop;
use crate::features::window::theme_look::{Look, Tone, scrim, tone_with};

/// The preview's size in points.
pub const SIZE: (f64, f64) = (520.0, 340.0);
const SIDEBAR: f64 = 0.30;
const GAP: f64 = 6.0;
/// The miniature is drawn at this fraction of the real window's sizes.
const SCALE: f64 = 0.8;

#[derive(Clone)]
struct State {
    theme: SpaceTheme,
    look: Look,
    resolved: Option<Resolved>,
    /// The sample toast (the editor shows it; the store's pictures leave it out).
    toast: bool,
}

pub struct ChromeIvars {
    state: RefCell<Option<State>>,
}

define_class!(
    /// The sidebar, page, command bar and toast, drawn over the backdrop.
    // SAFETY: NSView may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxThemePreviewChrome"]
    #[ivars = ChromeIvars]
    struct Chrome;

    impl Chrome {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty: NSRect) {
            let Some(state) = self.ivars().state.borrow().clone() else {
                return;
            };
            draw(self.bounds().size, &state);
        }
    }
);

fn srgb((c, a): ([f64; 3], f64)) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(c[0], c[1], c[2], a)
}

fn rounded(rect: NSRect, radius: f64, fill: &NSColor) {
    fill.setFill();
    let r = radius.min(rect.size.height / 2.0).min(rect.size.width / 2.0);
    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(rect, r, r).fill();
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

fn text(s: &str, at: (f64, f64), font: &NSFont, color: &NSColor) {
    let ns = NSString::from_str(s);
    // SAFETY: both keys are immutable extern statics; the values are a font and a colour.
    let attrs = unsafe {
        NSDictionary::from_slices(
            &[NSFontAttributeName, NSForegroundColorAttributeName],
            &[
                &*(font as *const NSFont as *const AnyObject),
                &*(color as *const NSColor as *const AnyObject),
            ],
        )
    };
    // SAFETY: drawing into the current view's context, from `draw_rect`.
    unsafe { ns.drawAtPoint_withAttributes(NSPoint::new(at.0, at.1), Some(&attrs)) };
}

fn draw(size: NSSize, st: &State) {
    let (w, h) = (size.width, size.height);
    let l = &st.look;
    let Some(r) = &st.resolved else { return };
    let dark = r.dark;
    let tone = |t: Tone| tone_with(l, t, dark);
    let ty = Typography;
    let title_font = ty.font_for(Role::TabTitle, Text::Label, Weight::Regular);
    let small = ty.font_for(Role::Ui, Text::Micro, Weight::Regular);
    let side_w = (w * SIDEBAR).round();

    // The sidebar's tint, then the scrim over it, as the window stacks them.
    if let Some(t) = l.tint {
        srgb((t, l.tint_alpha)).setFill();
        objc2_app_kit::NSRectFillUsingOperation(
            rect(0.0, 0.0, side_w, h),
            objc2_app_kit::NSCompositingOperation::SourceOver,
        );
    }
    if let Some(s) = scrim(r, SIDEBAR, WCAG_AA, l) {
        srgb(([s.rgb.0 / 255.0, s.rgb.1 / 255.0, s.rgb.2 / 255.0], s.alpha)).setFill();
        objc2_app_kit::NSRectFillUsingOperation(
            rect(0.0, 0.0, side_w, h),
            objc2_app_kit::NSCompositingOperation::SourceOver,
        );
    }

    // Favourites grid.
    let (cell, gap) = (24.0, 8.0);
    for i in 0..3 {
        let x = 12.0 + f64::from(i) * (cell + gap);
        rounded(rect(x, 14.0, cell, cell), l.radius * 0.6, &srgb(tone(Tone::Glass2)));
        rounded(rect(x + 7.0, 21.0, 10.0, 10.0), 5.0, &srgb(tone(Tone::Ink2)));
    }
    text("Tabs", (14.0, 52.0), &small, &srgb(tone(Tone::Ink3)));

    // Rows: selected, hovered, plain, sleeping.
    let row_h = (l.row_height * SCALE).round();
    let rows: [(&str, Option<Tone>, f64); 4] = [
        ("Onyx docs", Some(Tone::Selected), 1.0),
        ("Rust forum", Some(Tone::Hover), 1.0),
        ("Release notes", None, 1.0),
        ("Sleeping tab", None, 0.55),
    ];
    for (i, (title, fill, alpha)) in rows.iter().enumerate() {
        let y = 68.0 + i as f64 * row_h;
        if let Some(t) = fill {
            rounded(rect(6.0, y + 1.0, side_w - 12.0, row_h - 2.0), l.radius, &srgb(tone(*t)));
        }
        let (ink, ia) = tone(Tone::Ink);
        let (ink2, i2a) = tone(Tone::Ink2);
        let mid = y + row_h / 2.0;
        rounded(rect(14.0, mid - 6.0, 12.0, 12.0), 6.0, &srgb((ink2, i2a * alpha)));
        text(
            title,
            (32.0, mid - 8.0),
            &title_font,
            &srgb((ink, ia * alpha)),
        );
    }

    // The page.
    let page = rect(side_w + GAP, GAP, w - side_w - 2.0 * GAP, h - 2.0 * GAP);
    rounded(page, l.radius, &NSColor::textBackgroundColor());
    let line = NSColor::quaternaryLabelColor();
    for (i, frac) in [0.5, 0.8, 0.7, 0.6].iter().enumerate() {
        rounded(
            rect(page.origin.x + 16.0, page.origin.y + 100.0 + i as f64 * 14.0, (page.size.width - 32.0) * frac, 6.0),
            3.0,
            &line,
        );
    }

    // The command bar, in the sidebar tint when there is one, else the theme's.
    let tint = onyx_browser::tint::tint_for_theme(&st.theme);
    let bar_w = (page.size.width * 0.82).min(320.0);
    let bar = rect(page.origin.x + (page.size.width - bar_w) / 2.0, page.origin.y + 14.0, bar_w, 112.0);
    let radius = if (l.radius - onyx_core::theme::overrides::BASE_RADIUS).abs() < f64::EPSILON {
        16.0
    } else {
        l.radius * 1.6
    };
    let path = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(bar, radius, radius);
    let c = |t: onyx_browser::tint::Rgb| {
        NSColor::colorWithSRGBRed_green_blue_alpha(
            f64::from(t.0) / 255.0,
            f64::from(t.1) / 255.0,
            f64::from(t.2) / 255.0,
            1.0,
        )
    };
    if let Some(g) = NSGradient::initWithStartingColor_endingColor(NSGradient::alloc(), &c(tint.g1), &c(tint.g2)) {
        g.drawInBezierPath_angle(&path, -60.0);
    }
    let bar_ink = |a: f64| match l.ink {
        Some(i) => srgb((i, a)),
        None if tint.light_text => srgb(([234.0 / 255.0, 242.0 / 255.0, 241.0 / 255.0], a)),
        None => srgb(([18.0 / 255.0, 22.0 / 255.0, 23.0 / 255.0], a)),
    };
    let field_font = ty.font_for(Role::Ui, Text::Body, Weight::Regular);
    text("Search or enter address", (bar.origin.x + 14.0, bar.origin.y + 12.0), &field_font, &bar_ink(0.6));
    let wash = if tint.light_text { 1.0 } else { 0.0 };
    let sel = match l.selected {
        Some(s) => srgb((s, 0.55)),
        None => NSColor::colorWithWhite_alpha(wash, 0.14),
    };
    rounded(rect(bar.origin.x + 6.0, bar.origin.y + 42.0, bar_w - 12.0, 28.0), l.radius, &sel);
    text("Open Onyx documentation", (bar.origin.x + 16.0, bar.origin.y + 49.0), &small, &bar_ink(1.0));
    text("Search the web for onyx", (bar.origin.x + 16.0, bar.origin.y + 80.0), &small, &bar_ink(0.75));

    if !st.toast {
        return;
    }
    // A sample toast, drawn like the real pill (rounded, padded) and kept inside the preview.
    let toast_bg = l.tint.map_or_else(NSColor::windowBackgroundColor, |t| srgb((t, 1.0)));
    let toast_ink = l.ink.map_or_else(NSColor::labelColor, |i| srgb((i, 1.0)));
    let toast = rect(page.origin.x + 14.0, page.origin.y + page.size.height - 44.0, 104.0, 30.0);
    let toast_radius = if l.custom_radius { l.radius.max(10.0) } else { 10.0 };
    rounded(toast, toast_radius, &toast_bg);
    // The hairline the real pill has, so it shows on a page of its own colour.
    NSColor::colorWithSRGBRed_green_blue_alpha(0.5, 0.5, 0.5, 0.45).setStroke();
    let edge = NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(toast, toast_radius, toast_radius);
    edge.setLineWidth(0.5);
    edge.stroke();
    text("Theme saved", (toast.origin.x + 14.0, toast.origin.y + 7.0), &small, &toast_ink);
}

/// The preview: a container holding the backdrop and the chrome over it.
pub struct Preview {
    pub view: Retained<NSView>,
    backdrop: Retained<Backdrop>,
    chrome: Retained<Chrome>,
}

impl Preview {
    pub fn new(mtm: MainThreadMarker) -> Preview {
        let frame = rect(0.0, 0.0, SIZE.0, SIZE.1);
        let view = NSView::initWithFrame(NSView::alloc(mtm), frame);
        view.setWantsLayer(true);
        // The editor window is always dark; the miniature shows the window as it will look,
        // so it takes the app's real appearance.
        view.setAppearance(Some(&objc2_app_kit::NSApplication::sharedApplication(mtm).effectiveAppearance()));
        if let Some(layer) = view.layer() {
            layer.setCornerRadius(12.0);
            layer.setMasksToBounds(true);
        }
        let backdrop = Backdrop::new(mtm, frame);
        let chrome: Retained<Chrome> = {
            let this = Chrome::alloc(mtm).set_ivars(ChromeIvars {
                state: RefCell::new(None),
            });
            // SAFETY: NSView's designated initialiser.
            unsafe { msg_send![super(this), initWithFrame: frame] }
        };
        let fill = NSAutoresizingMaskOptions::ViewWidthSizable | NSAutoresizingMaskOptions::ViewHeightSizable;
        for v in [&*backdrop as &NSView, &*chrome as &NSView] {
            v.setAutoresizingMask(fill);
            view.addSubview(v);
        }
        view.setAccessibilityElement(true);
        view.setAccessibilityRole(Some(unsafe { objc2_app_kit::NSAccessibilityImageRole }));
        view.setAccessibilityLabel(Some(&NSString::from_str(
            "Preview of the theme: a sidebar with tabs, a page, the command bar and a toast",
        )));
        Preview {
            view,
            backdrop,
            chrome,
        }
    }

    /// Shows `theme`; `cx` supplies the dark style and the data folder (for the image).
    pub fn show(&self, cx: &AppContext, theme: &SpaceTheme) {
        self.show_with(cx, theme, true);
    }

    /// As [`show`](Self::show), with the sample toast left out or in.
    pub fn show_with(&self, cx: &AppContext, theme: &SpaceTheme, toast: bool) {
        let paint = theme
            .overrides
            .background
            .as_ref()
            .and_then(|bg| super::background::load(cx.mtm, &cx.data_dir, bg));
        self.backdrop.set_background(paint);
        self.backdrop.set_theme(theme.clone(), super::env(cx));
        // The window's blur stands behind the real backdrop; the preview has nothing behind
        // it, so its underlay colour is laid down first.
        if let (Some(r), Some(layer)) = (self.backdrop.resolved(), self.view.layer()) {
            let u = r.underlay;
            let cg = NSColor::colorWithSRGBRed_green_blue_alpha(u.0 / 255.0, u.1 / 255.0, u.2 / 255.0, 1.0).CGColor();
            // SAFETY: -[CALayer setBackgroundColor:] takes a CGColor, which the layer retains.
            let () = unsafe { msg_send![&*layer, setBackgroundColor: &*cg] };
        }
        *self.chrome.ivars().state.borrow_mut() = Some(State {
            theme: theme.clone(),
            look: Look::from(&theme.overrides),
            resolved: self.backdrop.resolved(),
            toast,
        });
        self.chrome.setNeedsDisplay(true);
    }

    /// Whether the preview resolved dark, and its underlay (for the Auto colours).
    pub fn dark_and_underlay(&self) -> (bool, onyx_core::theme::Rgb) {
        self.backdrop
            .resolved()
            .map_or((false, onyx_core::theme::Rgb(0.0, 0.0, 0.0)), |r| (r.dark, r.underlay))
    }

    /// The preview as PNG bytes.
    pub fn png(&self) -> Option<Vec<u8>> {
        render_png(&self.view)
    }
}

/// `view` as PNG bytes, as AppKit draws it.
pub fn render_png(view: &NSView) -> Option<Vec<u8>> {
    view.layoutSubtreeIfNeeded();
    let bounds = view.bounds();
    let rep = view.bitmapImageRepForCachingDisplayInRect(bounds)?;
    view.cacheDisplayInRect_toBitmapImageRep(bounds, &rep);
    // SAFETY: the rep was just made and filled by AppKit.
    let data = unsafe {
        rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }?;
    Some(data.to_vec())
}
