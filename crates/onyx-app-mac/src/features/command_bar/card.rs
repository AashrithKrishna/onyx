//! The Ctrl+Tab card: a row of tab tiles (180 x 112 pt picture, then the title), the
//! highlighted one outlined, sleeping ones dimmed. Drawn in the space's tint, never key.

use std::cell::RefCell;
use onyx_core::fonts::{Text, Weight};

use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSAccessibility, NSBackingStoreType, NSBox, NSBoxType, NSColor, NSImage, NSImageScaling,
    NSImageView, NSLineBreakMode, NSPanel, NSTextAlignment, NSTextField, NSTitlePosition, NSWindow, NSWindowOrderingMode, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString, ns_string};
use onyx_browser::tint::Tint;

use super::panel::TintView;
use crate::context::Typography;

const PIC_W: f64 = 180.0;
const PIC_H: f64 = 112.0;
const GAP: f64 = 12.0;
const PAD: f64 = 16.0;
const TITLE_H: f64 = 18.0;

pub struct CardTile {
    pub title: String,
    pub host: String,
    /// The tab's last snapshot, from the page cache.
    pub snapshot: Option<Retained<NSImage>>,
    pub icon: Option<Retained<NSImage>>,
    pub asleep: bool,
}

pub struct Card {
    mtm: MainThreadMarker,
    panel: Retained<NSPanel>,
    tint: Retained<TintView>,
    frames: RefCell<Vec<Retained<NSBox>>>,
    light: std::cell::Cell<bool>,
    title_font: Retained<objc2_app_kit::NSFont>,
}

impl Card {
    pub fn new(mtm: MainThreadMarker, typography: &Typography) -> Card {
        let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
            NSPanel::alloc(mtm),
            NSRect::new(NSPoint::ZERO, NSSize::new(400.0, 170.0)),
            NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
            NSBackingStoreType::Buffered,
            true,
        );
        // SAFETY: the card keeps the panel; AppKit must not release it on close.
        unsafe { panel.setReleasedWhenClosed(false) };
        panel.setOpaque(false);
        panel.setBackgroundColor(Some(&NSColor::clearColor()));
        panel.setHasShadow(true);
        panel.setIgnoresMouseEvents(true);
        panel.setAccessibilityLabel(Some(ns_string!("Tab switcher")));
        let tint = TintView::new(mtm, 18.0);
        panel.setContentView(Some(&tint));
        Card {
            mtm,
            panel,
            tint,
            frames: RefCell::default(),
            light: std::cell::Cell::new(true),
            title_font: typography.font(Text::Label, Weight::Regular),
        }
    }

    fn ink(&self, alpha: f64) -> Retained<NSColor> {
        if self.light.get() {
            NSColor::colorWithSRGBRed_green_blue_alpha(0.918, 0.949, 0.945, alpha)
        } else {
            NSColor::colorWithSRGBRed_green_blue_alpha(0.07, 0.086, 0.09, alpha)
        }
    }

    fn glass(&self, alpha: f64) -> Retained<NSColor> {
        NSColor::colorWithWhite_alpha(if self.light.get() { 1.0 } else { 0.0 }, alpha)
    }

    pub fn show(&self, parent: &NSWindow, tint: Tint, tiles: &[CardTile], index: usize) {
        let mtm = self.mtm;
        self.light.set(tint.light_text);
        self.tint.set_tint(tint);
        for f in self.frames.borrow_mut().drain(..) {
            f.removeFromSuperview();
        }
        let n = tiles.len() as f64;
        let size = NSSize::new(
            PAD * 2.0 + n * PIC_W + (n - 1.0).max(0.0) * GAP,
            PAD * 2.0 + PIC_H + 6.0 + TITLE_H,
        );
        let pf = parent.frame();
        self.panel.setFrame_display(
            NSRect::new(
                NSPoint::new(
                    pf.origin.x + ((pf.size.width - size.width) / 2.0).round(),
                    pf.origin.y + ((pf.size.height - size.height) / 2.0).round(),
                ),
                size,
            ),
            false,
        );
        self.tint.setFrame(NSRect::new(NSPoint::ZERO, size));
        let total = tiles.len();
        let mut frames = Vec::new();
        for (i, t) in tiles.iter().enumerate() {
            let x = PAD + i as f64 * (PIC_W + GAP);
            let tile = NSBox::initWithFrame(
                NSBox::alloc(mtm),
                NSRect::new(
                    NSPoint::new(x - 4.0, PAD - 4.0),
                    NSSize::new(PIC_W + 8.0, PIC_H + 6.0 + TITLE_H + 8.0),
                ),
            );
            tile.setBoxType(NSBoxType::Custom);
            tile.setTitlePosition(NSTitlePosition::NoTitle);
            tile.setContentViewMargins(NSSize::new(0.0, 0.0));
            tile.setCornerRadius(12.0);
            tile.setFillColor(&NSColor::clearColor());
            tile.setBorderColor(&self.ink(1.0));
            tile.setBorderWidth(0.0);

            let pic = NSBox::initWithFrame(
                NSBox::alloc(mtm),
                NSRect::new(
                    NSPoint::new(4.0, 4.0 + TITLE_H + 6.0),
                    NSSize::new(PIC_W, PIC_H),
                ),
            );
            pic.setBoxType(NSBoxType::Custom);
            pic.setTitlePosition(NSTitlePosition::NoTitle);
            pic.setContentViewMargins(NSSize::new(0.0, 0.0));
            pic.setBorderWidth(0.0);
            pic.setCornerRadius(9.0);
            pic.setFillColor(&self.glass(0.07));
            let image = NSImageView::new(mtm);
            match &t.snapshot {
                Some(s) => {
                    image.setImage(Some(s));
                    image.setImageScaling(NSImageScaling::ScaleAxesIndependently);
                    image.setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(PIC_W, PIC_H)));
                }
                None => {
                    // The site's icon, else a monogram tile for its host, never a bare globe.
                    let icon = t
                        .icon
                        .clone()
                        .or_else(|| {
                            let url = url::Url::parse(&format!("https://{}/", t.host)).ok()?;
                            Some(crate::features::favicons::monogram(&url, 32.0))
                        })
                        .or_else(|| {
                            NSImage::imageWithSystemSymbolName_accessibilityDescription(
                                ns_string!("globe"),
                                None,
                            )
                        });
                    image.setImage(icon.as_deref());
                    image.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
                    image.setContentTintColor(Some(&self.ink(0.75)));
                    image.setFrame(NSRect::new(
                        NSPoint::new((PIC_W - 32.0) / 2.0, (PIC_H - 32.0) / 2.0),
                        NSSize::new(32.0, 32.0),
                    ));
                }
            }
            pic.addSubview(&image);
            tile.addSubview(&pic);

            let text = if t.asleep {
                format!("{} \u{b7} Asleep", t.title)
            } else {
                t.title.clone()
            };
            let title = NSTextField::labelWithString(&NSString::from_str(&text), mtm);
            title.setFont(Some(&self.title_font));
            title.setTextColor(Some(&self.ink(if t.asleep { 0.6 } else { 1.0 })));
            title.setAlignment(NSTextAlignment::Center);
            title.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
            title.setFrame(NSRect::new(
                NSPoint::new(4.0, 4.0),
                NSSize::new(PIC_W, TITLE_H - 2.0),
            ));
            tile.addSubview(&title);
            if t.asleep {
                pic.setAlphaValue(0.5);
            }
            tile.setAccessibilityElement(true);
            let spoken = if t.host.is_empty() {
                format!("{text}, {} of {total}", i + 1)
            } else {
                format!("{text}, {}, {} of {total}", t.host, i + 1)
            };
            tile.setAccessibilityLabel(Some(&NSString::from_str(&spoken)));
            self.tint.addSubview(&tile);
            frames.push(tile);
        }
        *self.frames.borrow_mut() = frames;
        self.highlight(index);
        if !self.panel.isVisible() {
            // SAFETY: both windows are alive; the child is removed again in `hide`.
            unsafe { parent.addChildWindow_ordered(&self.panel, NSWindowOrderingMode::Above) };
        }
        self.panel.orderFront(None);
    }

    pub fn highlight(&self, index: usize) {
        for (i, f) in self.frames.borrow().iter().enumerate() {
            let on = i == index;
            f.setBorderWidth(if on { 2.0 } else { 0.0 });
            let fill = if on {
                self.glass(0.12)
            } else {
                NSColor::clearColor()
            };
            f.setFillColor(&fill);
            f.setAccessibilitySelected(on);
        }
    }

    pub fn hide(&self) {
        if let Some(parent) = self.panel.parentWindow() {
            parent.removeChildWindow(&self.panel);
        }
        self.panel.orderOut(None);
        // The tiles hold decoded tab pictures: give them back until the card shows again.
        for f in self.frames.borrow_mut().drain(..) {
            f.removeFromSuperview();
        }
    }
}
