//! A short summary of a macOS `.ips` crash report (a header JSON line, then a body JSON).

use serde_json::Value;

const UNAVAILABLE: &str = "Crash report (details unavailable)";

/// App version, OS version, exception type, signal and the top 8 symbols of the faulting
/// thread. Malformed input gives a fixed line.
pub fn summary(ips: &str) -> String {
    try_summary(ips).unwrap_or_else(|| UNAVAILABLE.to_string())
}

fn try_summary(ips: &str) -> Option<String> {
    let (head, body) = ips.split_once('\n')?;
    let head: Value = serde_json::from_str(head).ok()?;
    let body: Value = serde_json::from_str(body).ok()?;
    let text = |v: &Value| v.as_str().unwrap_or("unknown").to_string();
    let mut out = format!(
        "Onyx {} on {}\nException: {} ({})\n",
        text(&head["app_version"]),
        text(&head["os_version"]),
        text(&body["exception"]["type"]),
        text(&body["exception"]["signal"])
    );
    let faulting = body["faultingThread"].as_u64()? as usize;
    let frames = body["threads"].get(faulting)?["frames"].as_array()?;
    out.push_str("Faulting thread:\n");
    for (i, f) in frames.iter().take(8).enumerate() {
        out.push_str(&format!("  {i}  {}\n", f["symbol"].as_str().unwrap_or("?")));
    }
    Some(out)
}

/// A hand-written report with fake names and paths.
#[cfg(test)]
pub(crate) const FIXTURE: &str = concat!(
    r#"{"app_name":"onyx","app_version":"1.0.0","os_version":"macOS 15.5 (24F74)","timestamp":"2026-12-05 12:00:00.00 +0000"}"#,
    "\n",
    r#"{"exception":{"type":"EXC_BAD_ACCESS","signal":"SIGSEGV"},"faultingThread":1,"threads":[{"frames":[{"symbol":"idle"}]},{"frames":[{"symbol":"f0"},{"symbol":"f1"},{"symbol":"f2"},{"symbol":"f3"},{"symbol":"f4"},{"symbol":"f5"},{"symbol":"f6"},{"symbol":"f7"},{"symbol":"f8"}]}]}"#
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ips_summary_reads_fixture_and_survives_garbage() {
        let s = summary(FIXTURE);
        assert!(s.contains("Onyx 1.0.0 on macOS 15.5"));
        assert!(s.contains("EXC_BAD_ACCESS (SIGSEGV)"));
        assert!(s.contains("  7  f7") && !s.contains("f8") && !s.contains("idle"));
        for bad in ["", "not json", "{}\n{}", "{\"a\":1}\nnope"] {
            assert_eq!(summary(bad), UNAVAILABLE);
        }
    }
}
