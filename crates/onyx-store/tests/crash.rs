#![cfg(unix)]

use std::collections::HashSet;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use onyx_core::model::Parent;
use onyx_store::tabs::{LoadOutcome, TabStore};

/// Builds the example (a no-op when current) and returns its path. `cargo test --test crash`
/// alone doesn't build examples, so we do.
fn writer_path() -> std::path::PathBuf {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let status = Command::new(cargo)
        .args(["build", "-q", "-p", "onyx-store", "--example", "writer"])
        .status()
        .unwrap();
    assert!(status.success());
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(
        || std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target"),
        Into::into,
    );
    target.join("debug/examples/writer")
}

#[test]
fn kill_minus_nine_never_loses_last_good_state() {
    let writer = writer_path();
    assert!(writer.exists(), "missing {}", writer.display());
    let mut seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    for round in 0..20 {
        let dir = tempfile::tempdir().unwrap();
        let mut child = Command::new(&writer)
            .arg(dir.path())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line.trim(), "ready");
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        std::thread::sleep(Duration::from_millis(5 + u64::from(seed >> 8) % 196));
        child.kill().unwrap(); // SIGKILL, on this test's own child only
        child.wait().unwrap();

        let loaded = TabStore::open(dir.path().to_path_buf()).load(0.0);
        assert!(
            matches!(
                loaded.outcome,
                LoadOutcome::Loaded | LoadOutcome::Recovered { .. }
            ),
            "round {round}: {:?}",
            loaded.outcome
        );
        let spaces: HashSet<_> = loaded.tree.spaces.iter().map(|s| s.id).collect();
        for item in &loaded.tree.items {
            if let Parent::Tabs { space_id } = &item.parent {
                assert!(spaces.contains(space_id), "round {round}: orphaned item");
            }
        }
    }
}
