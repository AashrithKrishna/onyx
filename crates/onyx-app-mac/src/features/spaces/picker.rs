//! The icon picker: a popover with Symbols / Emoji / Picture, a search field, a grid of cells
//! (the dot first, as in Nook), the system emoji palette, a picture chooser and a colour well.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSButton, NSColor, NSColorSpace, NSColorWell,
    NSColorWellStyle, NSLayoutAttribute, NSOpenPanel, NSPopover,
    NSPopoverBehavior, NSScrollView, NSSearchField, NSSegmentSwitchTracking,
    NSSegmentedControl, NSStackView, NSStackViewGravity, NSTextField,
    NSUserInterfaceLayoutOrientation, NSView, NSViewController,
};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSRectEdge, NSSize, NSString, ns_string};
use onyx_core::icon::{COMMON_EMOJI, Glyph, Icon, Rgb, is_emoji, search_symbols};

use super::icons;

const CELL: f64 = 34.0;
const COLUMNS: usize = 8;
const WIDTH: f64 = CELL * COLUMNS as f64 + 16.0;

pub type OnPick = Box<dyn Fn(Icon)>;

pub struct PickerIvars {
    icon: RefCell<Icon>,
    on_pick: OnPick,
    icons_dir: PathBuf,
    /// 0 symbols, 1 emoji, 2 picture.
    mode: Cell<isize>,
    /// The wire value of each grid cell, by tag.
    cells: RefCell<Vec<String>>,
    grid: RefCell<Option<Retained<NSView>>>,
    search: RefCell<Option<Retained<NSSearchField>>>,
    popover: RefCell<Option<Retained<NSPopover>>>,
}

define_class!(
    /// The popover's controller and the target of its controls.
    // SAFETY: NSObject has no subclassing requirements and this class has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "OnyxIconPicker"]
    #[ivars = PickerIvars]
    pub struct IconPicker;

    // SAFETY: NSObjectProtocol has no extra requirements.
    unsafe impl NSObjectProtocol for IconPicker {}

    impl IconPicker {
        #[unsafe(method(modeChanged:))]
        fn mode_changed(&self, sender: Option<&NSSegmentedControl>) {
            if let Some(s) = sender {
                self.ivars().mode.set(s.selectedSegment());
            }
            self.fill_grid();
        }

        #[unsafe(method(searchChanged:))]
        fn search_changed(&self, _sender: Option<&AnyObject>) {
            let text = self.query();
            // A typed or palette-inserted emoji is picked at once.
            if is_emoji(&text) && text.chars().count() <= 8 {
                self.pick(Glyph::Emoji(text), true);
                return;
            }
            self.fill_grid();
        }

        #[unsafe(method(cellPicked:))]
        fn cell_picked(&self, sender: Option<&NSButton>) {
            let wire = sender.and_then(|b| self.ivars().cells.borrow().get(b.tag() as usize).cloned());
            if let Some(w) = wire {
                self.pick(Glyph::parse(&w), true);
            }
        }

        #[unsafe(method(palette:))]
        fn palette(&self, _sender: Option<&AnyObject>) {
            let mtm = self.mtm();
            if let Some(s) = self.ivars().search.borrow().as_ref()
                && let Some(w) = s.window()
            {
                w.makeFirstResponder(Some(s));
            }
            NSApplication::sharedApplication(mtm).orderFrontCharacterPalette(None);
        }

        #[unsafe(method(choosePicture:))]
        fn choose_picture(&self, _sender: Option<&AnyObject>) {
            let panel = NSOpenPanel::openPanel(self.mtm());
            panel.setCanChooseDirectories(false);
            panel.setAllowsMultipleSelection(false);
            let types: Vec<Retained<NSString>> = ["png", "jpg", "jpeg", "heic", "gif", "tiff", "webp"]
                .iter()
                .map(|t| NSString::from_str(t))
                .collect();
            #[allow(deprecated, reason = "allowedContentTypes needs the UniformTypeIdentifiers crate")]
            panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&types)));
            let (shown, this) = (panel.clone(), objc2::Message::retain(self));
            crate::features::window::sheet::panel(&panel, self.mtm(), move |chosen| {
                let Some(path) = chosen.then(|| shown.URLs().firstObject().and_then(|u| u.path())).flatten() else {
                    return;
                };
                match icons::import_picture(std::path::Path::new(&path.to_string()), &this.ivars().icons_dir) {
                    Ok(id) => this.pick(Glyph::Image(id), true),
                    Err(e) => {
                        if let Some(b) = crate::features::window::browser() {
                            b.toast(&e);
                        }
                    }
                }
            });
        }

        #[unsafe(method(colourChanged:))]
        fn colour_changed(&self, sender: Option<&NSColorWell>) {
            let Some(c) = sender.and_then(|w| w.color().colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())) else {
                return;
            };
            let byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            let rgb = Rgb {
                r: byte(c.redComponent()),
                g: byte(c.greenComponent()),
                b: byte(c.blueComponent()),
            };
            self.ivars().icon.borrow_mut().colour = rgb;
            let glyph = self.ivars().icon.borrow().glyph.clone();
            self.pick(glyph, false);
        }
    }
);

thread_local! {
    /// The open picker, kept alive while its popover shows.
    static OPEN: RefCell<Option<Retained<IconPicker>>> = const { RefCell::new(None) };
}

fn label_for(wire: &str) -> String {
    match Glyph::parse(wire) {
        Glyph::Dot => "Dot".into(),
        Glyph::Symbol(s) => s.replace('.', " "),
        Glyph::Emoji(e) => e,
        Glyph::Image(_) => "Picture".into(),
    }
}

impl IconPicker {
    /// Opens the picker under `relative_to`. `title` is "Space icon" or "Profile icon";
    /// `with_colour` shows the colour well. `on_pick` runs on every change.
    pub fn show(
        mtm: MainThreadMarker,
        relative_to: &NSView,
        current: Icon,
        title: &str,
        with_colour: bool,
        icons_dir: PathBuf,
        on_pick: OnPick,
    ) {
        let mode = match current.glyph {
            Glyph::Emoji(_) => 1,
            Glyph::Image(_) => 2,
            _ => 0,
        };
        let colour = current.colour;
        let this = Self::alloc(mtm).set_ivars(PickerIvars {
            icon: RefCell::new(current),
            on_pick,
            icons_dir,
            mode: Cell::new(mode),
            cells: RefCell::default(),
            grid: RefCell::default(),
            search: RefCell::default(),
            popover: RefCell::default(),
        });
        // SAFETY: NSObject's designated initialiser.
        let this: Retained<Self> = unsafe { msg_send![super(this), init] };
        let target: &AnyObject = &this;

        let heading = NSTextField::labelWithString(&NSString::from_str(title), mtm);
        heading.setFont(Some(&crate::context::Typography.font(onyx_core::fonts::Text::Body, onyx_core::fonts::Weight::Regular)));
        let labels = NSArray::from_retained_slice(&[
            NSString::from_str("Symbols"),
            NSString::from_str("Emoji"),
            NSString::from_str("Picture"),
        ]);
        // SAFETY: `IconPicker` implements `modeChanged:` and lives while the popover shows.
        let segments = unsafe {
            NSSegmentedControl::segmentedControlWithLabels_trackingMode_target_action(
                &labels,
                NSSegmentSwitchTracking::SelectOne,
                Some(target),
                Some(sel!(modeChanged:)),
                mtm,
            )
        };
        segments.setSelectedSegment(mode);
        segments.setAccessibilityLabel(Some(ns_string!("Icon kind")));

        let search = NSSearchField::new(mtm);
        search.setPlaceholderString(Some(ns_string!("Search symbols or type an emoji")));
        search.setAccessibilityLabel(Some(ns_string!("Search icons")));
        // SAFETY: as for the segments.
        unsafe {
            search.setTarget(Some(target));
            search.setAction(Some(sel!(searchChanged:)));
        }

        let grid = NSView::initWithFrame(
            NSView::alloc(mtm),
            NSRect::new(NSPoint::ZERO, NSSize::new(WIDTH - 16.0, CELL)),
        );
        grid.setAccessibilityRole(Some(ns_string!("AXList")));
        grid.setAccessibilityLabel(Some(ns_string!("Icons")));
        let scroll = NSScrollView::new(mtm);
        scroll.setDocumentView(Some(&grid));
        scroll.setHasVerticalScroller(true);
        scroll.setDrawsBackground(false);
        scroll.heightAnchor().constraintEqualToConstant(CELL * 6.0).setActive(true);

        let button = |title: &str, action| {
            // SAFETY: as for the segments.
            let b = unsafe {
                NSButton::buttonWithTitle_target_action(&NSString::from_str(title), Some(target), Some(action), mtm)
            };
            b.setAccessibilityLabel(Some(&NSString::from_str(title.trim_end_matches('…'))));
            b
        };
        let row = NSStackView::new(mtm);
        row.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        row.addView_inGravity(&button("Emoji & symbols…", sel!(palette:)), NSStackViewGravity::Leading);
        row.addView_inGravity(&button("Choose picture…", sel!(choosePicture:)), NSStackViewGravity::Leading);
        if with_colour {
            let well = NSColorWell::colorWellWithStyle(NSColorWellStyle::Minimal, mtm);
            well.setColor(&NSColor::colorWithSRGBRed_green_blue_alpha(
                f64::from(colour.r) / 255.0,
                f64::from(colour.g) / 255.0,
                f64::from(colour.b) / 255.0,
                1.0,
            ));
            well.setAccessibilityLabel(Some(ns_string!("Icon colour")));
            // SAFETY: as for the segments.
            unsafe {
                well.setTarget(Some(target));
                well.setAction(Some(sel!(colourChanged:)));
            }
            row.addView_inGravity(&well, NSStackViewGravity::Trailing);
        }

        let stack = NSStackView::new(mtm);
        stack.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        stack.setAlignment(NSLayoutAttribute::Leading);
        stack.setSpacing(10.0);
        stack.setEdgeInsets(objc2_foundation::NSEdgeInsets { top: 12.0, left: 8.0, bottom: 12.0, right: 8.0 });
        for v in [&*heading as &NSView, &segments, &search, &scroll, &row] {
            stack.addView_inGravity(v, NSStackViewGravity::Top);
        }
        for v in [&*search as &NSView, &scroll, &row] {
            v.widthAnchor().constraintEqualToConstant(WIDTH - 16.0).setActive(true);
        }
        let vc = NSViewController::new(mtm);
        vc.setView(&stack);
        let popover = NSPopover::new(mtm);
        popover.setBehavior(NSPopoverBehavior::Transient);
        popover.setContentViewController(Some(&vc));

        *this.ivars().grid.borrow_mut() = Some(grid);
        *this.ivars().search.borrow_mut() = Some(search);
        *this.ivars().popover.borrow_mut() = Some(popover.clone());
        this.fill_grid();
        OPEN.with(|o| *o.borrow_mut() = Some(this));
        popover.showRelativeToRect_ofView_preferredEdge(relative_to.bounds(), relative_to, NSRectEdge::MaxY);
    }

    fn query(&self) -> String {
        self.ivars()
            .search
            .borrow()
            .as_ref()
            .map(|s| s.stringValue().to_string())
            .unwrap_or_default()
    }

    /// Sends the new icon; closes the popover after a glyph pick.
    fn pick(&self, glyph: Glyph, close: bool) {
        let icon = {
            let mut i = self.ivars().icon.borrow_mut();
            i.glyph = glyph;
            i.clone()
        };
        (self.ivars().on_pick)(icon);
        if close && let Some(p) = self.ivars().popover.borrow().as_ref() {
            p.close();
        }
        if close {
            OPEN.with(|o| o.borrow_mut().take());
        } else {
            self.fill_grid();
        }
    }

    /// Lays the current mode's cells out, 8 per row, top to bottom.
    fn fill_grid(&self) {
        let mtm = self.mtm();
        let Some(grid) = self.ivars().grid.borrow().clone() else {
            return;
        };
        for v in grid.subviews().iter() {
            v.removeFromSuperview();
        }
        let query = self.query();
        let mut wires = vec![String::new()];
        match self.ivars().mode.get() {
            0 => wires.extend(search_symbols(&query).into_iter().map(str::to_owned)),
            1 => wires.extend(COMMON_EMOJI.iter().map(|e| (*e).to_owned())),
            _ => {
                if let Glyph::Image(_) = self.ivars().icon.borrow().glyph {
                    wires.push(self.ivars().icon.borrow().glyph.to_wire());
                }
            }
        }
        let current = self.ivars().icon.borrow().clone();
        let rows = wires.len().div_ceil(COLUMNS);
        let height = (rows as f64 * CELL).max(CELL);
        grid.setFrameSize(NSSize::new(WIDTH - 16.0, height));
        let target: &AnyObject = self;
        for (i, wire) in wires.iter().enumerate() {
            let icon = Icon { glyph: Glyph::parse(wire), colour: current.colour };
            let image = icons::image(&icon, 26.0, &self.ivars().icons_dir, true);
            // SAFETY: `IconPicker` implements `cellPicked:` and outlives its grid.
            let b = unsafe { NSButton::buttonWithImage_target_action(&image, Some(target), Some(sel!(cellPicked:)), mtm) };
            b.setBordered(false);
            b.setTag(i as isize);
            let (col, row) = (i % COLUMNS, i / COLUMNS);
            // The grid isn't flipped: row 0 sits at the top.
            b.setFrame(NSRect::new(
                NSPoint::new(col as f64 * CELL, height - (row as f64 + 1.0) * CELL),
                NSSize::new(CELL, CELL),
            ));
            b.setAccessibilityLabel(Some(&NSString::from_str(&label_for(wire))));
            let selected = *wire == current.glyph.to_wire();
            b.setAccessibilitySelected(selected);
            if selected {
                b.setWantsLayer(true);
                // SAFETY: a layer-backed view's layer is a CALayer with these setters.
                unsafe {
                    let layer: Option<Retained<AnyObject>> = msg_send![&*b, layer];
                    if let Some(layer) = layer {
                        let cg = crate::features::window::look::accent().CGColor();
                        let () = msg_send![&*layer, setBorderColor: &*cg];
                        let () = msg_send![&*layer, setBorderWidth: 2.0f64];
                        let () = msg_send![&*layer, setCornerRadius: 9.0f64];
                    }
                }
            }
            grid.addSubview(&b);
        }
        *self.ivars().cells.borrow_mut() = wires;
    }
}
