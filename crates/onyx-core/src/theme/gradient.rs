//! Zen's gradient constants (`ZenGradientGenerator.mjs`, tag 1.25b, lines 7–30) and the
//! picker's macOS opacity range (`theme-picker.inc`). Copied exactly.

pub const MIN_LAYER_ALPHA: f64 = 0.2; // kMinLayerAlpha
pub const MAX_LAYER_ALPHA: f64 = 0.88; // kMaxLayerAlpha
pub const MIN_TRANSLUCENT_LAYER_ALPHA: f64 = 0.85; // kMinTranslucentLayerAlpha
pub const MIN_WINDOW_ALPHA: f64 = 0.35; // kMinWindowAlpha
pub const MAX_WINDOW_ALPHA: f64 = 1.0; // kMaxWindowAlpha
pub const TEXT_OPACITY: f64 = 0.9; // kTextOpacity
pub const TEXT_TINT: f64 = 0.12; // kTextTint
pub const GRADIENT_STOPS: usize = 12; // kGradientStops
pub const GRADIENT_CHROMA: f64 = 0.0; // kGradientChroma
pub const GRADIENT_HUE_EASE: f64 = 0.0; // kGradientHueEase
pub const BASE_GRADIENT_START: f64 = 0.0; // kBaseGradientStart
pub const BASE_GRADIENT_END: f64 = 0.75; // kBaseGradientEnd
pub const OVERLAY_START: f64 = 0.0; // kOverlayStart
pub const OVERLAY_END: f64 = 1.0; // kOverlayEnd
pub const OVERLAY_MAX_ALPHA: f64 = 0.9; // kOverlayMaxAlpha
pub const OVERLAY_STRIPS: usize = 64; // kOverlayStrips
pub const OVERLAY_ANGLE: f64 = 180.0; // kOverlayAngle
pub const OVERLAY_REFERENCE_ASPECT: f64 = 16.0 / 10.0; // kOverlayReferenceAspect
pub const DARK_UNDERLAY: [f64; 3] = [19.0, 19.0, 19.0]; // kDarkUnderlay
pub const LIGHT_UNDERLAY: [f64; 3] = [255.0, 255.0, 255.0]; // kLightUnderlay
pub const CUSTOM_GRADIENT_ANGLE: f64 = -30.0; // kCustomGradientAngle
pub const GRAIN_DEFAULT: f64 = 10.0 / 16.0; // kGrainDefault
/// The picker allows three dots.
pub const MAX_DOTS: usize = 3;
/// macOS opacity slider range and default (`theme-picker.inc`).
pub const MIN_OPACITY: f64 = 0.30;
pub const MAX_OPACITY: f64 = 0.80;
pub const DEFAULT_OPACITY: f64 = 0.4;
