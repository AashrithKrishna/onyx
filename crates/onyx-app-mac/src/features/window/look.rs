//! The window's look in AppKit: the space's theme behind the sidebar and page,
//! the invisible 8 pt gap between them, and the sidebar's colours as dynamic `NSColor`s.

use std::cell::RefCell;
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::{
    AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSBitmapImageRep, NSBox, NSBoxType, NSColor, NSColorSpace, NSDeviceRGBColorSpace, NSImage,
    NSSplitView, NSTitlePosition, NSView, NSWorkspace,
};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize};
use onyx_core::theme::gradient::{Env, Resolved, rasterize};
use onyx_core::theme::texture::texture_tile;
use onyx_core::theme::{SpaceTheme, Texture};

use super::theme_look::{Tone, image_size_for, tone};
use crate::features::pager::picture::PictureView;
use crate::features::themes::background::{Paint, fit_rect};

pub(crate) const GAP: f64 = 8.0;

static GAP_BITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(GAP.to_bits());

/// The gap around the page now (`layout.content_gap`; the divider between sidebar and page too).
pub(crate) fn gap() -> f64 {
    f64::from_bits(GAP_BITS.load(std::sync::atomic::Ordering::Relaxed))
}

pub(crate) fn set_gap(v: f64) {
    GAP_BITS.store(
        v.clamp(0.0, 24.0).to_bits(),
        std::sync::atomic::Ordering::Relaxed,
    );
}
pub(crate) const PAGE_RADIUS: f64 = onyx_core::theme::overrides::BASE_RADIUS;

/// The sidebar container's frame before the layout sets its width.
pub(crate) const SIDEBAR_START: f64 = 260.0;

/// The corner radius of the page and rows now (the theme's override, else 10).
pub(crate) fn page_radius() -> f64 {
    super::theme_look::look().radius
}

/// The theme's accent when it has one, else the system's.
pub(crate) fn accent() -> Retained<NSColor> {
    match super::theme_look::look().accent {
        Some(c) => NSColor::colorWithSRGBRed_green_blue_alpha(c[0], c[1], c[2], 1.0),
        None => NSColor::controlAccentColor(),
    }
}

/// True when `appearance` (or the current drawing appearance) is dark.
pub(crate) fn is_dark(appearance: &NSAppearance) -> bool {
    // SAFETY: the appearance names are immutable extern statics.
    let names = unsafe { NSArray::from_slice(&[NSAppearanceNameDarkAqua, NSAppearanceNameAqua]) };
    appearance
        .bestMatchFromAppearancesWithNames(&names)
        // SAFETY: as above.
        .is_some_and(|n| &*n == unsafe { NSAppearanceNameDarkAqua })
}

fn ns_color((c, a): ([f64; 3], f64)) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(c[0], c[1], c[2], a)
}

/// A sidebar tone that follows the light or dark appearance and Increase Contrast.
pub(crate) fn color(t: Tone) -> Retained<NSColor> {
    let provider = RcBlock::new(move |appearance: NonNull<NSAppearance>| {
        // SAFETY: AppKit passes a valid appearance for the duration of the call.
        let c = ns_color(tone(t, is_dark(unsafe { appearance.as_ref() })));
        // Autoreleased: AppKit retains what it keeps, as with any `+color…` result.
        NonNull::new(Retained::autorelease_ptr(c)).expect("a retained colour is non-null")
    });
    // SAFETY: the block returns an autoreleased colour, as AppKit expects.
    unsafe { NSColor::colorWithName_dynamicProvider(None, &provider) }
}

/// A rounded, borderless box filled with `fill`, holding `content`.
pub(crate) fn rounded_box(
    mtm: MainThreadMarker,
    fill: &NSColor,
    radius: f64,
    margins: NSSize,
) -> Retained<NSBox> {
    let b = NSBox::new(mtm);
    b.setBoxType(NSBoxType::Custom);
    b.setTitlePosition(NSTitlePosition::NoTitle);
    b.setBorderWidth(0.0);
    b.setCornerRadius(radius);
    b.setFillColor(fill);
    b.setContentViewMargins(margins);
    b
}

/// Rounds a view's corners and clips its subviews (the web view) to them.
pub(crate) fn round_corners(view: &NSView, radius: f64) {
    view.setWantsLayer(true);
    // SAFETY: a layer-backed view's `layer` is a CALayer, which has these setters.
    unsafe {
        let layer: Option<Retained<objc2::runtime::AnyObject>> = msg_send![view, layer];
        if let Some(layer) = layer {
            let () = msg_send![&*layer, setCornerRadius: radius];
            let () = msg_send![&*layer, setMasksToBounds: true];
        }
    }
}

type OnResolved = Box<dyn Fn(&Resolved)>;

/// A cached image and the key it was made for.
type Cached<K> = RefCell<Option<(K, Retained<NSImage>)>>;

pub struct BackdropIvars {
    accent: RefCell<String>,
    theme: RefCell<Option<(SpaceTheme, Env)>>,
    resolved: RefCell<Option<Resolved>>,
    /// The rendered gradient and the pixel size it was rendered at.
    image: Cached<(u32, u32)>,
    /// The texture as a pattern colour, with the texture and strength it was made for.
    texture: RefCell<Option<(Texture, u32, Retained<NSColor>)>>,
    /// Called with each new resolution, so the sidebar can follow its light or dark and scrim.
    on_resolved: RefCell<Option<OnResolved>>,
    /// Tiles the texture over the gradient (a layer's pattern background).
    texture_view: Retained<NSView>,
    /// The theme's background image (fitted by [`Backdrop::place_background`]), its dimming,
    /// and the gradient, stacked in that order under the texture.
    background_view: Retained<PictureView>,
    dim_view: Retained<NSView>,
    gradient_view: Retained<PictureView>,
    /// The theme's background image, drawn under the gradient.
    background: RefCell<Option<Paint>>,
}

/// A rendered gradient: its theme (as text), its size and the picture.
type Raster = (String, (u32, u32), Retained<NSImage>);

thread_local! {
    /// The newest rendered gradients (see `Backdrop::gradient_image`).
    static RASTERS: RefCell<Vec<Raster>> = const { RefCell::new(Vec::new()) };
}

define_class!(
    /// The space's theme (Zen's gradient, texture and underlay), drawn behind the sidebar and
    /// around the page.
    // SAFETY: NSView may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxBackdrop"]
    #[ivars = BackdropIvars]
    pub struct Backdrop;

    impl Backdrop {
        #[unsafe(method(wantsUpdateLayer))]
        fn wants_update_layer(&self) -> bool {
            true
        }

        /// The theme as layers, not as drawing: the underlay is the layer's background colour,
        /// the theme's background image, its dimming, the window-sized gradient and the texture
        /// are subviews whose layers hold images. The render server uploads and scales them,
        /// instead of the CPU redrawing them into a half-float backing store at every space
        /// switch (tens of milliseconds in the commit after a swipe lifted).
        #[unsafe(method(updateLayer))]
        fn update_layer(&self) {
            let Some(layer) = self.layer() else { return };
            let iv = self.ivars();
            let resolved = iv.resolved.borrow().clone();
            let Some(resolved) = resolved else {
                layer.setBackgroundColor(None);
                iv.gradient_view.set_picture(None);
                iv.background_view.set_picture(None);
                iv.dim_view.setHidden(true);
                iv.texture_view.setHidden(true);
                return;
            };
            // The window's blur stands in for Zen's underlay when it has the theme's light or
            // dark; otherwise (or with Reduce Transparency) paint the underlay itself.
            let system_dark = is_dark(&self.effectiveAppearance());
            let reduce = NSWorkspace::sharedWorkspace()
                .accessibilityDisplayShouldReduceTransparency();
            if reduce || resolved.dark != system_dark {
                let u = resolved.underlay;
                let colour = NSColor::colorWithSRGBRed_green_blue_alpha(
                    u.0 / 255.0,
                    u.1 / 255.0,
                    u.2 / 255.0,
                    1.0,
                );
                layer.setBackgroundColor(Some(&colour.CGColor()));
            } else {
                layer.setBackgroundColor(None);
            }
            // The theme's background image, over the underlay and under the gradient.
            let paint = iv.background.borrow().clone();
            match &paint {
                Some(bg) => {
                    iv.background_view.set_picture_if_changed(Some(&bg.image));
                    iv.background_view.setHidden(false);
                    let dim = NSColor::colorWithSRGBRed_green_blue_alpha(0.0, 0.0, 0.0, bg.dim);
                    if let Some(l) = iv.dim_view.layer() {
                        l.setBackgroundColor(Some(&dim.CGColor()));
                    }
                    iv.dim_view.setHidden(bg.dim <= 0.0);
                }
                None => {
                    iv.background_view.set_picture_if_changed(None);
                    iv.background_view.setHidden(true);
                    iv.dim_view.setHidden(true);
                }
            }
            self.place_background();
            // The gradient: the same picture is not handed over again.
            let image = self.gradient_image(&resolved);
            iv.gradient_view.set_picture_if_changed(image.as_deref());
            let texture = iv.texture_view.clone();
            match self.texture_pattern(&resolved) {
                Some(pattern) => {
                    if let Some(l) = texture.layer() {
                        l.setBackgroundColor(Some(&pattern.CGColor()));
                    }
                    texture.setHidden(false);
                }
                None => texture.setHidden(true),
            }
        }

        #[unsafe(method(layout))]
        fn layout(&self) {
            // SAFETY: NSView's own `layout`.
            let () = unsafe { msg_send![super(self), layout] };
            self.place_background();
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            // An Auto theme, and an empty one, follow the system's light or dark.
            self.refresh();
        }
    }
);

impl Backdrop {
    pub(crate) fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(BackdropIvars {
            accent: RefCell::default(),
            theme: RefCell::default(),
            resolved: RefCell::default(),
            image: RefCell::default(),
            texture: RefCell::default(),
            on_resolved: RefCell::default(),
            texture_view: NSView::new(mtm),
            background_view: PictureView::new(mtm),
            dim_view: NSView::new(mtm),
            gradient_view: PictureView::new(mtm),
            background: RefCell::default(),
        });
        // SAFETY: NSView's designated initialiser.
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        this.setWantsLayer(true);
        if let Some(layer) = this.layer() {
            layer.setMasksToBounds(true);
        }
        let fill = objc2_app_kit::NSAutoresizingMaskOptions::ViewWidthSizable
            | objc2_app_kit::NSAutoresizingMaskOptions::ViewHeightSizable;
        let iv = this.ivars();
        for v in [
            &*iv.background_view as &NSView,
            &iv.dim_view,
            &iv.gradient_view,
        ] {
            v.setWantsLayer(true);
            v.setFrame(frame);
            v.setAutoresizingMask(fill);
            this.addSubview(v);
        }
        iv.background_view.setHidden(true);
        iv.dim_view.setHidden(true);
        let texture = this.ivars().texture_view.clone();
        texture.setWantsLayer(true);
        texture.setFrame(frame);
        texture.setHidden(true);
        texture.setAutoresizingMask(
            objc2_app_kit::NSAutoresizingMaskOptions::ViewWidthSizable
                | objc2_app_kit::NSAutoresizingMaskOptions::ViewHeightSizable,
        );
        this.addSubview(&texture);
        this
    }

    /// Keeps the current space's accent. The paint itself comes from [`Backdrop::set_theme`],
    /// which the themes feature calls for the current space before this runs.
    pub(crate) fn set_accent(&self, accent: &str) {
        if *self.ivars().accent.borrow() != accent {
            *self.ivars().accent.borrow_mut() = accent.to_string();
        }
    }

    /// Paints `theme`. `env` carries the user's dark style and bias; the system's light or
    /// dark and Reduce Transparency are read here.
    pub(crate) fn set_theme(&self, theme: SpaceTheme, env: Env) {
        let same = self
            .ivars()
            .theme
            .borrow()
            .as_ref()
            .is_some_and(|(t, e)| *t == theme && *e == env);
        if !same {
            *self.ivars().theme.borrow_mut() = Some((theme, env));
            self.refresh();
        }
    }

    /// Sets or clears the background image.
    pub(crate) fn set_background(&self, paint: Option<Paint>) {
        *self.ivars().background.borrow_mut() = paint;
        self.setNeedsDisplay(true);
    }

    /// The image behind the gradient, if the theme has one.
    /// Fits the background image to the view (the theme's fit mode).
    fn place_background(&self) {
        let iv = self.ivars();
        let paint = iv.background.borrow().clone();
        let Some(bg) = paint else { return };
        let bounds = self.bounds();
        let size = bg.image.size();
        let (x, y, w, h) = fit_rect(
            bg.fit,
            (size.width, size.height),
            (bounds.size.width, bounds.size.height),
        );
        iv.background_view
            .setFrame(NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)));
        iv.dim_view.setFrame(bounds);
    }

    pub(crate) fn has_background(&self) -> bool {
        self.ivars().background.borrow().is_some()
    }

    /// Rasterises the gradient and texture and draws them into the layer now, so the first
    /// frame that shows this backdrop (mid-swipe, at some opacity) only composites.
    pub(crate) fn warm(&self) {
        let resolved = self.ivars().resolved.borrow().clone();
        if let Some(resolved) = resolved {
            let _ = self.gradient_image(&resolved);
            let _ = self.texture_pattern(&resolved);
            self.displayIfNeeded();
        }
    }

    /// The theme last given to [`Backdrop::set_theme`].
    pub(crate) fn theme(&self) -> Option<SpaceTheme> {
        self.ivars().theme.borrow().as_ref().map(|(t, _)| t.clone())
    }

    /// The paint now on screen.
    pub(crate) fn resolved(&self) -> Option<Resolved> {
        self.ivars().resolved.borrow().clone()
    }

    pub(crate) fn set_on_resolved(&self, f: Box<dyn Fn(&Resolved)>) {
        *self.ivars().on_resolved.borrow_mut() = Some(f);
    }

    /// Re-resolves the theme (after a theme, appearance or accessibility change) and redraws.
    pub(crate) fn refresh(&self) {
        let Some((theme, env)) = self.ivars().theme.borrow().clone() else {
            return;
        };
        let env = Env {
            system_dark: is_dark(&self.effectiveAppearance()),
            reduce_transparency: NSWorkspace::sharedWorkspace()
                .accessibilityDisplayShouldReduceTransparency(),
            ..env
        };
        let resolved = theme.resolve(&env);
        if self.ivars().resolved.borrow().as_ref() == Some(&resolved) {
            return;
        }
        *self.ivars().image.borrow_mut() = None;
        *self.ivars().resolved.borrow_mut() = Some(resolved.clone());
        self.setNeedsDisplay(true);
        if let Some(f) = &*self.ivars().on_resolved.borrow() {
            f(&resolved);
        }
    }

    /// The rendered gradient for the current size, rebuilt only when the size crosses a step.
    fn gradient_image(&self, resolved: &Resolved) -> Option<Retained<NSImage>> {
        let b = self.convertRectToBacking(self.bounds()).size;
        let size = image_size_for(b.width, b.height);
        if let Some((s, image)) = &*self.ivars().image.borrow()
            && *s == size
        {
            return Some(image.clone());
        }
        // Swiping paints each space's theme into the stand-in backdrops again and again: one
        // raster per theme and size serves them all.
        let key = format!("{resolved:?}");
        let cached = RASTERS.with(|r| {
            r.borrow()
                .iter()
                .find(|(k, s, _)| *k == key && *s == size)
                .map(|(_, _, i)| i.clone())
        });
        let image = match cached {
            Some(image) => image,
            None => {
                let image = rgba_image(size.0, size.1, &rasterize(resolved, size.0, size.1))?;
                RASTERS.with(|r| {
                    let mut r = r.borrow_mut();
                    r.insert(0, (key, size, image.clone()));
                    r.truncate(8);
                });
                image
            }
        };
        *self.ivars().image.borrow_mut() = Some((size, image.clone()));
        Some(image)
    }

    /// The texture tile at its strength, as a pattern colour, made once per texture and strength.
    fn texture_pattern(&self, resolved: &Resolved) -> Option<Retained<NSColor>> {
        let strength = (resolved.texture_opacity.clamp(0.0, 1.0) * 255.0).round() as u32;
        if resolved.texture == Texture::None || strength == 0 {
            return None;
        }
        if let Some((t, s, c)) = &*self.ivars().texture.borrow()
            && (*t, *s) == (resolved.texture, strength)
        {
            return Some(c.clone());
        }
        let tile = texture_tile(resolved.texture)?;
        let k = f64::from(strength) / 255.0;
        // Premultiplied, so scaling every channel fades the speck.
        let bytes: Vec<u8> = tile
            .rgba
            .iter()
            .map(|&v| (f64::from(v) * k).round() as u8)
            .collect();
        let image = rgba_image(tile.size, tile.size, &bytes)?;
        let colour = NSColor::colorWithPatternImage(&image);
        *self.ivars().texture.borrow_mut() = Some((resolved.texture, strength, colour.clone()));
        Some(colour)
    }
}

/// Premultiplied sRGB RGBA8 rows (top row first) as an image.
pub(crate) fn rgba_image(width: u32, height: u32, rgba: &[u8]) -> Option<Retained<NSImage>> {
    let (w, h) = (width as usize, height as usize);
    if rgba.len() != w * h * 4 || w == 0 || h == 0 {
        return None;
    }
    // SAFETY: null planes ask AppKit to allocate the buffer; the sizes describe 8-bit RGBA,
    // 4 bytes per pixel, premultiplied (AppKit's default), which is what `rgba` holds.
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            w as isize,
            h as isize,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            (w * 4) as isize,
            32,
        )
    }?;
    let data = rep.bitmapData();
    if data.is_null() {
        return None;
    }
    // SAFETY: AppKit allocated w * h pixels of 4 bytes each for this rep.
    unsafe { std::slice::from_raw_parts_mut(data, w * h * 4) }.copy_from_slice(rgba);
    // The resolver's numbers are sRGB.
    let rep = rep
        .bitmapImageRepByRetaggingWithColorSpace(&NSColorSpace::sRGBColorSpace())
        .unwrap_or(rep);
    let image = NSImage::initWithSize(NSImage::alloc(), NSSize::new(w as f64, h as f64));
    image.addRepresentation(&rep);
    Some(image)
}

define_class!(
    /// A split view whose divider is the gap between the sidebar and the page: 8 pt, clear.
    // SAFETY: NSSplitView may be subclassed; this class adds no ivars and no Drop.
    #[unsafe(super(NSSplitView))]
    #[name = "OnyxGapSplitView"]
    pub struct GapSplitView;

    impl GapSplitView {
        #[unsafe(method(dividerThickness))]
        fn divider_thickness(&self) -> f64 {
            gap()
        }

        /// No grip dot: the gap is the divider.
        #[unsafe(method(drawDividerInRect:))]
        fn draw_divider(&self, _rect: NSRect) {}

        #[unsafe(method_id(dividerColor))]
        fn divider_color(&self) -> Retained<NSColor> {
            NSColor::clearColor()
        }
    }
);

impl GapSplitView {
    pub(crate) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        // SAFETY: NSSplitView's `init`.
        let this: Retained<Self> = unsafe { msg_send![Self::alloc(mtm), init] };
        this.setVertical(true);
        this
    }
}
