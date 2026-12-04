//! The window's look in AppKit: the space gradient and grain behind the sidebar and page,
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
    NSBitmapImageRep, NSBox, NSBoxType, NSCalibratedWhiteColorSpace, NSColor,
    NSCompositingOperation, NSGradient, NSImage, NSRectFillUsingOperation, NSSplitView,
    NSTitlePosition, NSView, NSWorkspace,
};
use objc2_foundation::{NSArray, NSRect, NSSize};

use super::theme_look::{Tone, stops, tone};

pub(crate) const GAP: f64 = 8.0;
pub(crate) const PAGE_RADIUS: f64 = 10.0;

/// True when `appearance` (or the current drawing appearance) is dark.
fn is_dark(appearance: &NSAppearance) -> bool {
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

/// A sidebar tone that follows the system's light or dark appearance.
pub(crate) fn color(t: Tone) -> Retained<NSColor> {
    let dark = ns_color(tone(t, true));
    let light = ns_color(tone(t, false));
    let provider = RcBlock::new(move |appearance: NonNull<NSAppearance>| {
        // SAFETY: AppKit passes a valid appearance for the duration of the call.
        let pick = if is_dark(unsafe { appearance.as_ref() }) {
            &dark
        } else {
            &light
        };
        NonNull::from(&**pick)
    });
    // SAFETY: the block returns a colour the block itself keeps alive, as AppKit expects.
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

pub struct BackdropIvars {
    accent: RefCell<String>,
    grain: Option<Retained<NSColor>>,
}

define_class!(
    /// The space gradient plus grain, drawn behind the sidebar and around the page.
    // SAFETY: NSView may be subclassed; the ivars need no special Drop handling.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxBackdrop"]
    #[ivars = BackdropIvars]
    pub struct Backdrop;

    impl Backdrop {
        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, dirty: NSRect) {
            let dark = is_dark(&self.effectiveAppearance());
            let reduce = NSWorkspace::sharedWorkspace()
                .accessibilityDisplayShouldReduceTransparency();
            // Translucent over the window's blur, unless the user asked for less transparency.
            let alpha = if reduce { 1.0 } else { 0.9 };
            let colors: Vec<_> = stops(&self.ivars().accent.borrow(), dark)
                .into_iter()
                .map(|c| ns_color((c, alpha)))
                .collect();
            let gradient = NSGradient::initWithColors(
                NSGradient::alloc(),
                &NSArray::from_retained_slice(&colors),
            );
            // -55°: the mockup's CSS 145deg (top-left to bottom-right) in AppKit's y-up space.
            if let Some(g) = gradient {
                g.drawInRect_angle(self.bounds(), -55.0);
            }
            if let Some(grain) = &self.ivars().grain {
                grain.set();
                NSRectFillUsingOperation(dirty, NSCompositingOperation::SourceOver);
            }
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn appearance_changed(&self) {
            self.setNeedsDisplay(true);
        }
    }
);

impl Backdrop {
    pub(crate) fn new(mtm: MainThreadMarker, frame: NSRect) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(BackdropIvars {
            accent: RefCell::default(),
            // Clean gradient by default (user's call); grain returns as an option in the 5a theme editor.
            grain: None,
        });
        // SAFETY: NSView's designated initialiser.
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: frame] };
        this.setWantsLayer(true);
        this
    }

    /// Redraws for the current space's accent.
    pub(crate) fn set_accent(&self, accent: &str) {
        if *self.ivars().accent.borrow() != accent {
            *self.ivars().accent.borrow_mut() = accent.to_string();
            self.setNeedsDisplay(true);
        }
    }
}

/// A 128 px tile of faint black and white specks.
#[allow(dead_code)] // kept for the 5a theme editor's grain option
fn grain() -> Option<Retained<NSImage>> {
    const SIDE: usize = 128;
    // SAFETY: null planes ask AppKit to allocate the buffer; the sizes describe 8-bit
    // grey + alpha, 2 bytes per pixel, which is what the loop below writes.
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            SIDE as isize,
            SIDE as isize,
            8,
            2,
            true,
            false,
            NSCalibratedWhiteColorSpace,
            (SIDE * 2) as isize,
            16,
        )
    }?;
    let data = rep.bitmapData();
    if data.is_null() {
        return None;
    }
    // SAFETY: AppKit allocated SIDE * SIDE pixels of 2 bytes each for this rep.
    let bytes = unsafe { std::slice::from_raw_parts_mut(data, SIDE * SIDE * 2) };
    let mut seed: u32 = 0x9e37_79b9;
    for px in bytes.as_chunks_mut::<2>().0 {
        // xorshift: cheap, fixed noise.
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let alpha = (seed % 14) as u8;
        // Premultiplied: a white speck's grey equals its alpha, a black one's is 0.
        px[0] = if seed & 0x100 == 0 { alpha } else { 0 };
        px[1] = alpha;
    }
    let image = NSImage::initWithSize(NSImage::alloc(), NSSize::new(SIDE as f64, SIDE as f64));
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
