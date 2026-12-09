//! The page script: injected at document end in all frames, in its own isolated content world,
//! finds login forms and reports them (never values until submit) through a strict, size-limited
//! message handler. Stub.

/// The isolated content world the script and its message handler live in.
#[allow(dead_code, reason = "used by the page script builder")]
pub const WORLD: &str = "OnyxPasswords";
