//! Restarting Onyx after Full Disk Access is granted: the tour comes back on the import scene
//! with Safari still to import.

use std::path::Path;
use std::process::{Command, Stdio};

use objc2::MainThreadMarker;
use onyx_onboarding::msg::Scene;
use onyx_onboarding::state;

/// `/bin/sh` arguments that wait for `pid` to exit, then start `exe` again. The path is passed
/// as an argument, never spliced into the script, so no quoting can break it. Running the
/// binary itself (not `open`) keeps the environment, so `ONYX_DATA_DIR` survives the restart.
pub fn command(pid: u32, exe: &Path) -> Vec<String> {
    vec![
        "-c".into(),
        r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done; exec "$2""#.into(),
        "sh".into(),
        pid.to_string(),
        exe.to_string_lossy().into_owned(),
    ]
}

/// Saves the resume state, starts the waiting shell, then quits (tabs flush) without the quit
/// warning: a cancelled quit would leave that shell waiting to start a second Onyx later.
pub fn restart(mtm: MainThreadMarker, data_dir: &Path) {
    if save_resume(data_dir).is_err() {
        eprintln!("onyx: couldn't save the tour before restarting");
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let spawned = Command::new("/bin/sh")
        .args(command(std::process::id(), &exe))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    if spawned.is_ok() {
        crate::features::shell::quit_without_asking(mtm);
    }
}

fn save_resume(data_dir: &Path) -> std::io::Result<()> {
    let mut s = state::load(data_dir);
    s.scene = Scene::Import;
    s.pending_safari = true;
    s.done = false;
    state::save(data_dir, &s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relaunch_command_waits_for_pid_and_quotes_bundle_path() {
        let exe = Path::new("/Applications/On \"yx\" $(rm -rf ~).app/Contents/MacOS/onyx");
        let args = command(4242, exe);
        assert_eq!(args[3], "4242");
        // The path is its own argument, byte for byte; the script never contains it.
        assert_eq!(args[4], exe.to_str().unwrap());
        assert!(!args[1].contains("rm -rf"));
        assert!(args[1].contains(r#"kill -0 "$1""#) && args[1].ends_with(r#"exec "$2""#));
    }

    #[test]
    fn relaunch_saves_resume_state_before_spawning() {
        let dir = tempfile::tempdir().unwrap();
        state::save(
            dir.path(),
            &state::OnboardingState {
                scene: Scene::Theme,
                ..Default::default()
            },
        )
        .unwrap();
        save_resume(dir.path()).unwrap();
        let s = state::load(dir.path());
        assert!(s.pending_safari);
        assert_eq!(s.resume_scene(), Scene::Import);
    }
}
