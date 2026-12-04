//! The release gate (filled in by the gate task).

use std::path::Path;

/// Until the gate lands: not recorded.
pub fn check(_root: &Path, _head: &str) -> Result<(), Vec<String>> {
    Err(vec!["gate not recorded".to_string()])
}
