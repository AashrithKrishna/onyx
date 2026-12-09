//! Stand-ins for what a neighbour space shows mid-swipe until it has a picture of its own: the
//! page area shows the tab's name and icon over the space's theme, and the sidebar column its
//! space name and tab titles. Made at idle, so a swipe never meets a blank or white area.
//!
//! The drawing runs on a background thread, into a bitmap of its own (AppKit lets a thread
//! draw into a bitmap context it made); the main thread only gathers what to draw and, at the
//! end, stores the finished picture.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::AnyThread;
use objc2_app_kit::{
    NSBitmapImageRep, NSColor, NSCompositingOperation, NSDeviceRGBColorSpace,
    NSFont, NSFontAttributeName, NSForegroundColorAttributeName, NSGraphicsContext, NSImage,
    NSMutableParagraphStyle, NSParagraphStyleAttributeName, NSRectFillUsingOperation, NSStringDrawing, NSTextAlignment, NSWorkspace,
};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize, NSString};
use onyx_core::model::{Item, ItemKind, Parent};
use onyx_core::theme::gradient::{Resolved, rasterize};
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::window::look::rgba_image;
use crate::features::window::theme_look::image_size_for;

/// Carries AppKit objects to the drawing thread and the finished picture back. The objects are
/// not used from the main thread while the other holds them.
pub(super) struct Hand<T>(pub T);
// SAFETY: see above; AppKit images, fonts and colours may be drawn with from any one thread.
unsafe impl<T> Send for Hand<T> {}

impl<T> Hand<T> {
    /// The object (a method, so a closure takes the whole `Hand` and stays `Send`).
    pub(super) fn into_inner(self) -> T {
        self.0
    }
}

/// Runs `work` (a drawing) on a background thread and hands its picture to `done` on the main
/// thread, where it only has to be stored.
pub(super) fn off_main(
    work: impl FnOnce() -> Option<Retained<NSImage>> + Send + 'static,
    done: impl FnOnce(Option<Retained<NSImage>>) + Send + 'static,
) {
    std::thread::spawn(move || {
        let image = Hand(work());
        dispatch2::DispatchQueue::main().exec_async(move || done(image.into_inner()));
    });
}

/// What a tab is called when it has no title yet.
fn title_of(item: &Item) -> String {
    let title = item.display_title();
    if !title.is_empty() {
        return title.to_owned();
    }
    item.url()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_else(|| "New tab".to_owned())
}

/// A private copy of `image` for the drawing thread: its pixels as a `CGImage` (immutable, so
/// safe to share), in a new `NSImage`. The favicon cache's own image stays with the main
/// thread, which keeps drawing it in the sidebar.
fn detached(image: &NSImage) -> Option<Retained<NSImage>> {
    // SAFETY: null rect, context and hints are allowed; AppKit picks the best rendition.
    let cg = unsafe { image.CGImageForProposedRect_context_hints(std::ptr::null_mut(), None, None) }?;
    let copy = NSImage::initWithCGImage_size(NSImage::alloc(), &cg, image.size());
    copy.setTemplate(image.isTemplate());
    Some(copy)
}

fn icon_of(item: &Item) -> Option<Retained<NSImage>> {
    let b = crate::features::window::normal()?;
    let image = b.favicons().image(item.url()?)?;
    detached(&image)
}

/// The tab selected in `space`.
fn selected_tab(cx: &AppContext, space: Uuid) -> Option<Item> {
    let c = cx.controller.borrow();
    let tab = *c.device().windows.first()?.selected_item_by_space.get(&space)?;
    c.tree().item(tab).cloned()
}

/// The page stand-in's title: the tab's, or the space's own name when it has no tab yet.
fn page_title(cx: &AppContext, space: Uuid, tab: Option<&Item>) -> String {
    match tab {
        Some(tab) => title_of(tab),
        None => {
            let c = cx.controller.borrow();
            c.tree().space(space).map(|s| s.name.clone()).unwrap_or_default()
        }
    }
}

/// `space`'s theme as it resolves now.
fn resolved(cx: &AppContext, space: Uuid) -> Option<Resolved> {
    let theme = {
        let c = cx.controller.borrow();
        onyx_browser::tint::space_theme(c.tree().space(space)?)
    };
    let env = crate::features::themes::env(cx);
    let env = onyx_core::theme::gradient::Env {
        system_dark: crate::features::window::look::is_dark(&objc2_app_kit::NSApplication::sharedApplication(cx.mtm).effectiveAppearance()),
        reduce_transparency: NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceTransparency(),
        ..env
    };
    Some(theme.resolve(&env))
}

/// Everything the drawing thread needs for a page stand-in.
pub(super) struct PageSpec {
    size: NSSize,
    resolved: Resolved,
    icon: Hand<Option<Retained<NSImage>>>,
    title: String,
}

/// Gathers what to draw for `space`'s selected tab (the main thread's part).
pub(super) fn page_spec(cx: &AppContext, space: Uuid, size: NSSize) -> Option<PageSpec> {
    page_spec_for(cx, space, selected_tab(cx, space), size)
}

fn page_spec_for(cx: &AppContext, space: Uuid, tab: Option<Item>, size: NSSize) -> Option<PageSpec> {
    let icon = tab.as_ref().and_then(icon_of).or_else(|| {
        NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str("globe"), None)
            .and_then(|g| detached(&g))
    });
    Some(PageSpec {
        size,
        resolved: resolved(cx, space)?,
        icon: Hand(icon),
        title: page_title(cx, space, tab.as_ref()),
    })
}

/// A split pane's stand-in for the sleeping `tab`: the page stand-in drawn at once, on the
/// main thread, from the space's resolved theme (the same picture as the pager's, so it does
/// not depend on a window's layer-backed backdrop being displayed).
pub(super) fn tab_stand_in(cx: &AppContext, tab: Uuid, size: NSSize) -> Option<Retained<NSImage>> {
    let (item, space) = {
        let c = cx.controller.borrow();
        (c.tree().item(tab)?.clone(), c.tree().space_id_of(tab)?)
    };
    render_page(page_spec_for(cx, space, Some(item), size)?)
}

/// A bitmap of `size` points (one pixel to a point) to draw into, and the draw.
fn draw_into(size: NSSize, draw: impl FnOnce()) -> Option<Retained<NSImage>> {
    let (w, h) = (size.width.max(1.0) as isize, size.height.max(1.0) as isize);
    // SAFETY: null planes ask AppKit to allocate the buffer; the sizes describe 8-bit RGBA.
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            w,
            h,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            w * 4,
            32,
        )
    }?;
    let ctx = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&ctx));
    draw();
    NSGraphicsContext::restoreGraphicsState_class();
    let image = NSImage::initWithSize(NSImage::alloc(), size);
    image.addRepresentation(&rep);
    Some(image)
}

/// `icon` for drawing in `ink`: a template image (a symbol, which AppKit draws black unless
/// told otherwise) is filled with the colour; any other image is as it is.
fn tinted(icon: &NSImage, ink: &NSColor, side: f64) -> Option<Retained<NSImage>> {
    if !icon.isTemplate() {
        return None;
    }
    let size = NSSize::new(side, side);
    draw_into(size, || {
        let rect = NSRect::new(NSPoint::ZERO, size);
        icon.drawInRect_fromRect_operation_fraction(rect, NSRect::ZERO, NSCompositingOperation::SourceOver, 1.0);
        ink.set();
        // Keep the colour only where the symbol drew.
        NSRectFillUsingOperation(rect, NSCompositingOperation::SourceIn);
    })
}

/// Draws `text` in `rect` (centred or not).
fn text_in(text: &str, rect: NSRect, font: &NSFont, ink: &NSColor, centre: bool) {
    let style = NSMutableParagraphStyle::new();
    if centre {
        style.setAlignment(NSTextAlignment::Center);
    }
    style.setLineBreakMode(objc2_app_kit::NSLineBreakMode::ByTruncatingTail);
    let keys: [&NSString; 3] =
        // SAFETY: immutable extern statics.
        unsafe { [NSFontAttributeName, NSForegroundColorAttributeName, NSParagraphStyleAttributeName] };
    let values: [&AnyObject; 3] = [font, ink, &style];
    let attributes = NSDictionary::from_slices(&keys, &values);
    // SAFETY: drawing into the current (this thread's) graphics context.
    unsafe { NSString::from_str(text).drawInRect_withAttributes(rect, Some(&attributes)) };
}

fn ink(r: &Resolved, alpha: f64) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(r.text.0 / 255.0, r.text.1 / 255.0, r.text.2 / 255.0, alpha)
}

/// Draws the page stand-in. Any thread.
pub(super) fn render_page(spec: PageSpec) -> Option<Retained<NSImage>> {
    let PageSpec { size, resolved, icon, title } = spec;
    let (gw, gh) = image_size_for(size.width, size.height);
    let pixels = rasterize(&resolved, gw, gh);
    // Dark text on a light page, light on a dark one (the theme's own text colour is made for
    // the sidebar over its window blur, which this page is not).
    let centre = ((gh / 2 * gw + gw / 2) * 4) as usize;
    // The gradient is premultiplied and often mostly clear, so what shows is the pixel plus
    // the underlay through whatever it leaves clear.
    let under = 0.299 * resolved.underlay.0 + 0.587 * resolved.underlay.1 + 0.114 * resolved.underlay.2;
    let luma = pixels.get(centre..centre + 4).map_or(0.5, |p| {
        let own = 0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2]);
        (own + (1.0 - f64::from(p[3]) / 255.0) * under) / 255.0
    });
    let shade = if luma > 0.55 { 0.1 } else { 0.95 };
    let ink = NSColor::colorWithSRGBRed_green_blue_alpha(shade, shade, shade, 0.85);
    let gradient = rgba_image(gw, gh, &pixels);
    draw_into(size, move || {
        let full = NSRect::new(NSPoint::ZERO, size);
        if let Some(g) = &gradient {
            g.drawInRect_fromRect_operation_fraction(full, NSRect::ZERO, NSCompositingOperation::SourceOver, 1.0);
        }
        let (mid_x, mid_y) = (size.width / 2.0, size.height / 2.0);
        if let Some(icon) = &icon.0 {
            let shown = tinted(icon, &ink, 40.0);
            shown.as_deref().unwrap_or(icon).drawInRect_fromRect_operation_fraction(
                NSRect::new(NSPoint::new(mid_x - 20.0, mid_y + 6.0), NSSize::new(40.0, 40.0)),
                NSRect::ZERO,
                NSCompositingOperation::SourceOver,
                0.9,
            );
        }
        let width = (size.width - 80.0).clamp(80.0, 420.0);
        text_in(
            &title,
            NSRect::new(NSPoint::new(mid_x - width / 2.0, mid_y - 28.0), NSSize::new(width, 22.0)),
            &crate::context::Typography.font(onyx_core::fonts::Text::Title, onyx_core::fonts::Weight::Regular),
            &ink,
            true,
        );
    })
}

/// The self-test's look at a split pane's stand-in: draws it for `tab`, saves it as a PNG in
/// `dir`, and says whether its top-left pixel carries the theme's gradient (the same alpha the
/// theme's own raster has there), which it would not if only the icon and name were drawn.
pub(crate) fn probe_tab_stand_in(cx: &AppContext, tab: Uuid, dir: &std::path::Path) -> Result<String, String> {
    let size = NSSize::new(400.0, 300.0);
    let space = cx.controller.borrow().tree().space_id_of(tab).ok_or("no space")?;
    let theme = resolved(cx, space).ok_or("no theme")?;
    let (gw, gh) = image_size_for(size.width, size.height);
    let expected = rasterize(&theme, gw, gh).get(3).copied().ok_or("empty raster")?;
    let image = tab_stand_in(cx, tab, size).ok_or("no stand-in")?;
    let rep = image
        .TIFFRepresentation()
        .and_then(|t| NSBitmapImageRep::imageRepWithData(&t))
        .ok_or("no bitmap")?;
    // SAFETY: a plain conversion of a bitmap to PNG bytes.
    if let Some(png) = unsafe {
        rep.representationUsingType_properties(objc2_app_kit::NSBitmapImageFileType::PNG, &NSDictionary::new())
    } {
        let _ = std::fs::write(dir.join("split-stand-in.png"), png.to_vec());
    }
    let got = rep.colorAtX_y(0, 0).map_or(0.0, |c| c.alphaComponent() * 255.0);
    if (got - f64::from(expected)).abs() <= 6.0 {
        Ok(format!("corner alpha {got:.0}, the theme's {expected}"))
    } else {
        Err(format!("corner alpha {got:.0}, the theme's {expected}"))
    }
}

/// Everything the drawing thread needs for a sidebar stand-in.
pub(super) struct SidebarSpec {
    size: NSSize,
    resolved: Resolved,
    name: String,
    rows: Vec<(Hand<Option<Retained<NSImage>>>, String)>,
}

/// Gathers what to draw for `space`'s sidebar (the main thread's part).
pub(super) fn sidebar_spec(cx: &AppContext, space: Uuid, size: NSSize) -> Option<SidebarSpec> {
    let (name, items) = {
        let c = cx.controller.borrow();
        let tree = c.tree();
        let name = tree.space(space)?.name.clone();
        let mut items: Vec<Item> = Vec::new();
        for parent in [Parent::Pinned { space_id: space }, Parent::Tabs { space_id: space }] {
            items.extend(tree.children(&parent).into_iter().cloned());
        }
        (name, items)
    };
    let rows = items
        .iter()
        .filter(|i| matches!(i.kind, ItemKind::Tab { .. }))
        .take(14)
        .map(|i| (Hand(icon_of(i)), title_of(i)))
        .collect();
    Some(SidebarSpec { size, resolved: resolved(cx, space)?, name, rows })
}

/// Draws the sidebar stand-in: the space's name and its tab titles, over nothing (the window's
/// own backdrop is the theme behind it). Any thread.
pub(super) fn render_sidebar(spec: SidebarSpec) -> Option<Retained<NSImage>> {
    let SidebarSpec { size, resolved, name, rows } = spec;
    draw_into(size, move || {
        let pad = 14.0;
        // Drawing is bottom-up: the name sits near the top.
        let mut y = size.height - 64.0;
        text_in(
            &name,
            NSRect::new(NSPoint::new(pad, y), NSSize::new(size.width - 2.0 * pad, 22.0)),
            &crate::context::Typography.font(onyx_core::fonts::Text::Title, onyx_core::fonts::Weight::Regular),
            &ink(&resolved, 0.9),
            false,
        );
        y -= 20.0;
        for (icon, title) in &rows {
            y -= 30.0;
            if y < 60.0 {
                break;
            }
            if let Some(icon) = &icon.0 {
                // A symbol (the globe) would draw black: fill it with the theme's text colour.
                let tinted = tinted(icon, &ink(&resolved, 0.85), 16.0);
                let icon = tinted.as_deref().unwrap_or(icon);
                icon.drawInRect_fromRect_operation_fraction(
                    NSRect::new(NSPoint::new(pad + 4.0, y + 3.0), NSSize::new(16.0, 16.0)),
                    NSRect::ZERO,
                    NSCompositingOperation::SourceOver,
                    1.0,
                );
            }
            text_in(
                title,
                NSRect::new(NSPoint::new(pad + 28.0, y), NSSize::new(size.width - 2.0 * pad - 28.0, 18.0)),
                &crate::context::Typography.font(onyx_core::fonts::Text::Body, onyx_core::fonts::Weight::Regular),
                &ink(&resolved, 0.7),
                false,
            );
        }
    })
}

/// What the page stand-in for `space` is made from: it is made again only when this changes.
pub(super) fn page_key(cx: &AppContext, space: Uuid, size: NSSize) -> Option<String> {
    let tab = selected_tab(cx, space);
    let theme = {
        let c = cx.controller.borrow();
        onyx_browser::tint::space_theme(c.tree().space(space)?)
    };
    Some(format!(
        "{}|{:?}|{theme:?}|{}x{}",
        page_title(cx, space, tab.as_ref()),
        tab.as_ref().and_then(Item::url),
        size.width,
        size.height
    ))
}

/// The same for the sidebar stand-in.
pub(super) fn sidebar_key(cx: &AppContext, space: Uuid, size: NSSize) -> Option<String> {
    // The slim sidebar (the "both" layout) has no titles to stand in for.
    if crate::features::sidebar::slim() {
        return None;
    }
    let c = cx.controller.borrow();
    let tree = c.tree();
    let mut key = format!("{}|{}x{}", tree.space(space)?.name, size.width, size.height);
    for parent in [Parent::Pinned { space_id: space }, Parent::Tabs { space_id: space }] {
        for item in tree.children(&parent) {
            key.push_str(&format!("|{}", title_of(item)));
        }
    }
    Some(key)
}

/// Writes a page and a sidebar stand-in for a dark and a light theme as PNGs in `dir` (the
/// self-test looks at them): `standin-page-dark.png`, `standin-sidebar-light.png`, and so on.
/// The stand-ins are drawn over the theme's own colour so the pictures read as they would.
pub(crate) fn write_samples(dir: &std::path::Path) {
    use onyx_core::theme::SpaceTheme;
    use onyx_core::theme::gradient::Env;
    let save = |image: &NSImage, under: (f64, f64, f64), size: NSSize, path: std::path::PathBuf| {
        let flat = draw_into(size, || {
            NSColor::colorWithSRGBRed_green_blue_alpha(under.0 / 255.0, under.1 / 255.0, under.2 / 255.0, 1.0).set();
            NSRectFillUsingOperation(NSRect::new(NSPoint::ZERO, size), NSCompositingOperation::SourceOver);
            image.drawInRect_fromRect_operation_fraction(
                NSRect::new(NSPoint::ZERO, size),
                NSRect::ZERO,
                NSCompositingOperation::SourceOver,
                1.0,
            );
        });
        let rep = flat
            .and_then(|f| f.TIFFRepresentation())
            .and_then(|t| NSBitmapImageRep::imageRepWithData(&t));
        // SAFETY: a plain conversion of a bitmap to PNG bytes.
        let png = rep.and_then(|r| unsafe {
            r.representationUsingType_properties(
                objc2_app_kit::NSBitmapImageFileType::PNG,
                &NSDictionary::new(),
            )
        });
        if let Some(png) = png {
            let _ = std::fs::write(path, png.to_vec());
        }
    };
    let globe = || NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str("globe"), None);
    for (name, dark) in [("dark", true), ("light", false)] {
        let env = Env { system_dark: dark, ..Env::default() };
        let resolved = SpaceTheme::default().resolve(&env);
        let under = (resolved.underlay.0, resolved.underlay.1, resolved.underlay.2);
        let page = NSSize::new(640.0, 400.0);
        let spec = PageSpec { size: page, resolved: resolved.clone(), icon: Hand(globe()), title: "Example page".into() };
        if let Some(image) = render_page(spec) {
            save(&image, under, page, dir.join(format!("standin-page-{name}.png")));
        }
        let side = NSSize::new(268.0, 420.0);
        let spec = SidebarSpec {
            size: side,
            resolved,
            name: "Personal".into(),
            rows: vec![
                (Hand(globe()), "First tab".into()),
                (Hand(crate::features::favicons::monogram(&url::Url::parse("https://example.org/").expect("url"), 16.0).into()), "Second tab".into()),
                (Hand(globe()), "A longer title that has to truncate at the edge".into()),
            ],
        };
        if let Some(image) = render_sidebar(spec) {
            save(&image, under, side, dir.join(format!("standin-sidebar-{name}.png")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use onyx_core::theme::SpaceTheme;
    use onyx_core::theme::gradient::Env;

    /// How far the most different pixel in the icon's box is from the page's own colour, 0 to 1.
    fn icon_contrast(dark: bool) -> f64 {
        let env = Env { system_dark: dark, ..Env::default() };
        let size = NSSize::new(200.0, 160.0);
        let resolved = SpaceTheme::default().resolve(&env);
        let under = 0.299 * resolved.underlay.0 + 0.587 * resolved.underlay.1 + 0.114 * resolved.underlay.2;
        let spec = PageSpec {
            size,
            resolved,
            icon: Hand(NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str("globe"),
                None,
            )),
            title: String::new(),
        };
        let image = render_page(spec).expect("a picture");
        let tiff = image.TIFFRepresentation().expect("pixels");
        let rep = NSBitmapImageRep::imageRepWithData(&tiff).expect("a bitmap");
        let (w, h) = (rep.pixelsWide() as usize, rep.pixelsHigh() as usize);
        let row = rep.bytesPerRow() as usize;
        let spp = rep.samplesPerPixel() as usize;
        // SAFETY: the rep owns `row * h` bytes.
        let px = unsafe { std::slice::from_raw_parts(rep.bitmapData(), row * h) };
        // What shows: the picture over the underlay it is drawn on.
        let luma = |x: usize, y: usize| {
            let p = &px[y * row + x * spp..];
            let a = f64::from(p[3]) / 255.0;
            let own = 0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2]);
            (own * a + (1.0 - a) * under) / 255.0
        };
        let page = luma(4, 4);
        // The icon sits 6..46 points above the middle (rows count from the top here).
        let (x0, x1) = (w / 2 - 20, w / 2 + 20);
        let (y0, y1) = (h / 2 - 46, h / 2 - 6);
        (y0..y1)
            .flat_map(|y| (x0..x1).map(move |x| (x, y)))
            .map(|(x, y)| (luma(x, y) - page).abs())
            .fold(0.0, f64::max)
    }

    #[test]
    fn template_icons_show_on_dark_and_light_themes() {
        assert!(icon_contrast(false) > 0.35, "light: {}", icon_contrast(false));
        assert!(icon_contrast(true) > 0.35, "dark: {}", icon_contrast(true));
    }

    /// The sidebar stand-in's symbol icon is drawn in the theme's text colour, so it shows on a
    /// dark theme instead of black on black.
    #[test]
    fn sidebar_symbol_icons_use_the_text_colour() {
        let env = Env { system_dark: true, ..Env::default() };
        let size = NSSize::new(260.0, 300.0);
        let resolved = SpaceTheme::default().resolve(&env);
        let light_text = resolved.text.0 > 128.0;
        assert!(light_text, "a dark system theme has light text");
        let spec = SidebarSpec {
            size,
            resolved,
            name: String::new(),
            rows: vec![(
                Hand(NSImage::imageWithSystemSymbolName_accessibilityDescription(
                    &NSString::from_str("globe"),
                    None,
                )),
                String::new(),
            )],
        };
        let image = render_sidebar(spec).expect("a picture");
        let tiff = image.TIFFRepresentation().expect("pixels");
        let rep = NSBitmapImageRep::imageRepWithData(&tiff).expect("a bitmap");
        let (h, row, spp) = (rep.pixelsHigh() as usize, rep.bytesPerRow() as usize, rep.samplesPerPixel() as usize);
        // SAFETY: the rep owns `row * h` bytes.
        let px = unsafe { std::slice::from_raw_parts(rep.bitmapData(), row * h) };
        // The icon box: x 18..34 points, y 95..111 points from the top.
        let scale = rep.pixelsWide() as f64 / size.width;
        let mut brightest = 0.0f64;
        let mut drawn = false;
        for y in (95.0 * scale) as usize..(111.0 * scale) as usize {
            for x in (18.0 * scale) as usize..(34.0 * scale) as usize {
                let p = &px[y * row + x * spp..];
                if spp == 4 && p[3] > 128 {
                    drawn = true;
                    brightest = brightest.max(f64::from(p[0]) / 255.0);
                }
            }
        }
        assert!(drawn, "the icon was not drawn");
        assert_eq!(brightest > 0.5, light_text, "icon brightness {brightest}");
    }
}
