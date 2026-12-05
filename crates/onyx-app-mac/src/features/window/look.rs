//! The window's look in AppKit: the space's theme behind the sidebar and page,
//! the invisible 8 pt gap between them, and the sidebar's colours as dynamic `NSColor`s.

use std::cell::RefCell;
use std::ptr::NonNull;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{
    AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSBitmapImageRep, NSBox, NSBoxType, NSColor, NSColorSpace,
    NSDeviceRGBColorSpace, NSImage, NSSplitView, NSTitlePosition, NSView,
    NSWorkspace,
};
use objc2_foundation::{NSArray, NSRect, NSSize};
use onyx_core::theme::gradient::{Env, Resolved, rasterize};
use onyx_core::theme::texture::texture_tile;
use onyx_core::theme::{SpaceTheme, Texture};

use super::theme_look::{Tone, image_size_for, tone};

pub(crate) const GAP: f64 = 8.0;
pub(crate) const PAGE_RADIUS: f64 = 10.0;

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
    /// The `CGImage` of the gradient picture, and the address of the one the layer holds.
    cg: RefCell<Option<(Retained<NSImage>, Retained<objc2_core_graphics::CGImage>)>>,
    applied: std::cell::Cell<usize>,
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

        /// The theme as layer contents, not as drawing: the window-sized gradient is handed to
        /// the render server as an image (a few milliseconds to upload) instead of being
        /// redrawn by the CPU into a half-float backing store at every space switch (tens of
        /// milliseconds in the commit after a swipe lifted).
        #[unsafe(method(updateLayer))]
        fn update_layer(&self) {
            eprintln!("UL {:.0}", crate::probe_ms());
            let Some(layer) = self.layer() else { return };
            let resolved = self.ivars().resolved.borrow().clone();
            let Some(resolved) = resolved else {
                layer.setBackgroundColor(None);
                // SAFETY: `None` clears the contents.
                unsafe { layer.setContents(None) };
                self.ivars().texture_view.setHidden(true);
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
            // The same picture gives the same `CGImage`, so the render server is not handed
            // (and does not upload) a window-sized image again for a redraw that changed
            // nothing in it.
            let image = self.gradient_image(&resolved);
            // (The cache keeps the picture itself, so its address cannot be reused by another.)
            let cached = self
                .ivars()
                .cg
                .borrow()
                .as_ref()
                .filter(|(i, _)| image.as_ref().is_some_and(|new| std::ptr::eq(&**i, &**new)))
                .map(|(_, c)| c.clone());
            let cg = cached.or_else(|| {
                let image = image?;
                // SAFETY: a null rect, context and hints are all valid for this call.
                let cg = unsafe { image.CGImageForProposedRect_context_hints(std::ptr::null_mut(), None, None) }?;
                *self.ivars().cg.borrow_mut() = Some((image, cg.clone()));
                Some(cg)
            });
            let at = cg.as_ref().map_or(0, |c| Retained::as_ptr(c) as usize);
            if self.ivars().applied.replace(at) != at {
                // SAFETY: a CGImage is a valid layer contents object (toll-free bridged).
                unsafe {
                    match &cg {
                        Some(cg) => layer.setContents(Some(&*(Retained::as_ptr(cg) as *const AnyObject))),
                        None => layer.setContents(None),
                    }
                }
            }
            let texture = self.ivars().texture_view.clone();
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
            cg: RefCell::default(),
            applied: std::cell::Cell::new(0),
        });
        // SAFETY: NSView's designated initialiser.
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        this.setWantsLayer(true);
        if let Some(layer) = this.layer() {
            // SAFETY: an immutable extern static.
            layer.setContentsGravity(unsafe { objc2_quartz_core::kCAGravityResize });
        }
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
            GAP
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
