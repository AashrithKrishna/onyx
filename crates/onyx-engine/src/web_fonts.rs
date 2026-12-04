//! The fonts websites get when they do not set their own.

use serde::{Deserialize, Serialize};

/// `None` leaves the engine's own default.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebFonts {
    pub standard: Option<String>,
    pub serif: Option<String>,
    pub sans: Option<String>,
    pub fixed: Option<String>,
    pub default_size: u32,
    pub fixed_size: u32,
    pub minimum_size: u32,
}

impl Default for WebFonts {
    fn default() -> Self {
        Self {
            standard: None,
            serif: None,
            sans: None,
            fixed: None,
            default_size: 16,
            fixed_size: 13,
            minimum_size: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_fonts_default_is_all_none_and_serialises() {
        let w = WebFonts::default();
        assert!(w.standard.is_none() && w.serif.is_none() && w.sans.is_none() && w.fixed.is_none());
        assert_eq!((w.default_size, w.fixed_size, w.minimum_size), (16, 13, 0));
        let json = serde_json::to_string(&w).unwrap();
        assert_eq!(serde_json::from_str::<WebFonts>(&json).unwrap(), w);
    }
}
