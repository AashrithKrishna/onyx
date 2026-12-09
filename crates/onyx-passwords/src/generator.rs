//! Strong password generation ("Use a strong password"): length, character classes, and a
//! form that avoids look-alike characters. Uses the OS random source only.

/// Options for [`generate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    pub length: usize,
    pub symbols: bool,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            length: 20,
            symbols: true,
        }
    }
}

/// A new random password. Stub: returns an empty string until the generator builder fills it in.
pub fn generate(_opts: Options) -> String {
    String::new()
}
