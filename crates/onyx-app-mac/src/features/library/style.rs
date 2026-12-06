//! The Library's look, from mockup section 3: a deep teal gradient, pale ink, dark rail chips,
//! translucent space columns. Small builders shared by the sections.

use objc2::rc::Retained;
use objc2::MainThreadMarker;
use objc2_app_kit::{
    NSBox, NSBoxType, NSColor, NSFont, NSImage, NSLayoutAttribute, NSLineBreakMode, NSStackView,
    NSStackViewGravity, NSTextAlignment, NSTextField, NSTitlePosition,
    NSUserInterfaceLayoutOrientation, NSView,
};
use objc2_foundation::{NSSize, NSString};

objc2::define_class!(
    /// A view whose origin is the top left, so a list in a scroll view starts at the top.
    // SAFETY: NSView may be subclassed; no ivars.
    #[unsafe(super(NSView))]
    #[thread_kind = objc2::MainThreadOnly]
    #[name = "OnyxLibraryFlipped"]
    pub struct Flipped;

    impl Flipped {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }
    }
);

/// Makes `list` the content of `scroll`, hung from the top edge and as wide as the scroll view.
pub fn list_in_scroll(mtm: MainThreadMarker, scroll: &objc2_app_kit::NSScrollView, list: &NSView) {
    use objc2::msg_send;
    // SAFETY: NSView's designated initialiser.
    let doc: Retained<Flipped> = unsafe { msg_send![mtm.alloc::<Flipped>(), init] };
    doc.addSubview(list);
    scroll.setDocumentView(Some(&doc));
    let clip = scroll.contentView();
    doc.setTranslatesAutoresizingMaskIntoConstraints(false);
    list.setTranslatesAutoresizingMaskIntoConstraints(false);
    for (a, b) in [
        (doc.leadingAnchor(), clip.leadingAnchor()),
        (doc.trailingAnchor(), clip.trailingAnchor()),
    ] {
        a.constraintEqualToAnchor(&b).setActive(true);
    }
    doc.topAnchor().constraintEqualToAnchor(&clip.topAnchor()).setActive(true);
    for (a, b) in [(list.leadingAnchor(), doc.leadingAnchor()), (list.trailingAnchor(), doc.trailingAnchor())] {
        a.constraintEqualToAnchor(&b).setActive(true);
    }
    list.topAnchor().constraintEqualToAnchor(&doc.topAnchor()).setActive(true);
    list.bottomAnchor().constraintEqualToAnchor(&doc.bottomAnchor()).setActive(true);
}

/// The mockup's gradient stops (`--g1`, `--g2`, `--g3`).
pub const GRADIENT: [u32; 3] = [0x0f3b40, 0x1d5a52, 0x2a6f6a];

pub fn hex(rgb: u32, alpha: f64) -> Retained<NSColor> {
    let c = |shift: u32| f64::from((rgb >> shift) & 0xff) / 255.0;
    NSColor::colorWithSRGBRed_green_blue_alpha(c(16), c(8), c(0), alpha)
}

/// `--ink` (#eaf2f1) at `alpha`: 1 for titles, .75 for secondary text, .6 for quiet text.
pub fn ink(alpha: f64) -> Retained<NSColor> {
    hex(0xeaf2f1, alpha)
}

pub fn shade(alpha: f64) -> Retained<NSColor> {
    hex(0x000000, alpha)
}

pub fn light(alpha: f64) -> Retained<NSColor> {
    hex(0xffffff, alpha)
}

pub fn label(
    mtm: MainThreadMarker,
    text: &str,
    font: &NSFont,
    color: &NSColor,
) -> Retained<NSTextField> {
    let t = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    t.setFont(Some(font));
    t.setTextColor(Some(color));
    t.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    t
}

/// A rounded, filled box with no title; `border` draws a 1 pt line inside the edge.
pub fn rounded(
    mtm: MainThreadMarker,
    radius: f64,
    fill: &NSColor,
    border: Option<&NSColor>,
) -> Retained<NSBox> {
    let b = NSBox::new(mtm);
    b.setBoxType(NSBoxType::Custom);
    b.setTitlePosition(NSTitlePosition::NoTitle);
    b.setContentViewMargins(NSSize::new(0.0, 0.0));
    b.setCornerRadius(radius);
    b.setFillColor(fill);
    match border {
        Some(line) => {
            b.setBorderWidth(1.0);
            b.setBorderColor(line);
        }
        None => b.setBorderWidth(0.0),
    }
    b
}

pub fn symbol(name: &str) -> Option<Retained<NSImage>> {
    NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)
}

pub fn vstack(mtm: MainThreadMarker, spacing: f64) -> Retained<NSStackView> {
    let s = NSStackView::new(mtm);
    s.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    s.setAlignment(NSLayoutAttribute::Leading);
    s.setSpacing(spacing);
    s
}

pub fn hstack(mtm: MainThreadMarker, spacing: f64) -> Retained<NSStackView> {
    let s = NSStackView::new(mtm);
    s.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    s.setSpacing(spacing);
    s
}

/// Pins `view` to every edge of `to`, inset by `inset`.
pub fn pin(view: &NSView, to: &NSView, inset: f64) {
    view.setTranslatesAutoresizingMaskIntoConstraints(false);
    view.leadingAnchor()
        .constraintEqualToAnchor_constant(&to.leadingAnchor(), inset)
        .setActive(true);
    view.trailingAnchor()
        .constraintEqualToAnchor_constant(&to.trailingAnchor(), -inset)
        .setActive(true);
    view.topAnchor()
        .constraintEqualToAnchor_constant(&to.topAnchor(), inset)
        .setActive(true);
    view.bottomAnchor()
        .constraintEqualToAnchor_constant(&to.bottomAnchor(), -inset)
        .setActive(true);
}

/// Pins `view` to `to`'s sides and bottom, and `top` points below its top edge.
pub fn pin_under(view: &NSView, to: &NSView, top: f64) {
    view.setTranslatesAutoresizingMaskIntoConstraints(false);
    view.leadingAnchor().constraintEqualToAnchor(&to.leadingAnchor()).setActive(true);
    view.trailingAnchor().constraintEqualToAnchor(&to.trailingAnchor()).setActive(true);
    view.topAnchor().constraintEqualToAnchor_constant(&to.topAnchor(), top).setActive(true);
    view.bottomAnchor().constraintEqualToAnchor(&to.bottomAnchor()).setActive(true);
}

/// A centred empty state: an SF Symbol, a short line, and an optional button below.
pub fn empty_state(
    mtm: MainThreadMarker,
    icon: &str,
    title: &str,
    message: &str,
    fonts: (&NSFont, &NSFont),
    button: Option<&NSView>,
) -> Retained<NSView> {
    let stack = vstack(mtm, 10.0);
    stack.setAlignment(NSLayoutAttribute::CenterX);
    if let Some(image) = symbol(icon) {
        let view = objc2_app_kit::NSImageView::imageViewWithImage(&image, mtm);
        view.setContentTintColor(Some(&ink(0.6)));
        view.setSymbolConfiguration(Some(
            &objc2_app_kit::NSImageSymbolConfiguration::configurationWithPointSize_weight(
                28.0, 0.0,
            ),
        ));
        stack.addView_inGravity(&view, NSStackViewGravity::Center);
    }
    let heading = label(mtm, title, fonts.0, &ink(1.0));
    let body = NSTextField::wrappingLabelWithString(&NSString::from_str(message), mtm);
    body.setFont(Some(fonts.1));
    body.setTextColor(Some(&ink(0.75)));
    body.setAlignment(NSTextAlignment::Center);
    body.setPreferredMaxLayoutWidth(320.0);
    stack.addView_inGravity(&heading, NSStackViewGravity::Center);
    stack.addView_inGravity(&body, NSStackViewGravity::Center);
    if let Some(button) = button {
        stack.setCustomSpacing_afterView(16.0, &body);
        stack.addView_inGravity(button, NSStackViewGravity::Center);
    }
    let holder = NSView::new(mtm);
    holder.addSubview(&stack);
    stack.setTranslatesAutoresizingMaskIntoConstraints(false);
    stack
        .centerXAnchor()
        .constraintEqualToAnchor(&holder.centerXAnchor())
        .setActive(true);
    stack
        .centerYAnchor()
        .constraintEqualToAnchor_constant(&holder.centerYAnchor(), -20.0)
        .setActive(true);
    holder
}

/// The icon for a Library row of history, archive or media: the stored one, else a monogram.
/// Only a site that is an open tab in this window's tree is looked up when its icon is missing;
/// a history-only site is never contacted just because its row is on screen.
pub fn site_icon(cx: &crate::context::AppContext, url: &url::Url, side: f64) -> Option<Retained<NSImage>> {
    let browser = crate::features::window::browser()?;
    let favicons = browser.favicons();
    let key = onyx_browser::favicons::key(url);
    let open = key.is_some()
        && cx.controller.borrow().tree().items.iter().any(|i| {
            i.deleted_at.is_none() && i.url().and_then(onyx_browser::favicons::key) == key
        });
    Some(if open { favicons.row_icon(url, side) } else { favicons.image_or_monogram(url, side) })
}
