//! Page zoom: 1.0 is 100%.

pub trait PageZoom {
    fn zoom(&self) -> f64;
    fn set_zoom(&self, level: f64);
}
