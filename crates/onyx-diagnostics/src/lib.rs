//! Crash reports that never leave the machine: a panic hook, scrubbing, finding the last crash
//! and a "seen" marker. Pure Rust (no objc2), so it builds for Windows too.

pub mod hook;
pub mod ips;
pub mod report;
pub mod scrub;
