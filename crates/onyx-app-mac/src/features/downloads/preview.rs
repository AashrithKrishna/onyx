//! Quick Look for finished downloads.
//!
//! shortcut: this runs `qlmanage -p`, the system's own Quick Look command, instead of driving
//! `QLPreviewPanel` (no Rust binding for QuickLookUI is in the dependencies, and a panel data
//! source over a raw protocol was not worth the risk unseen). Upgrade to `QLPreviewPanel` for
//! arrow-key paging between several files.

use std::path::{Path, PathBuf};

use onyx_downloads::list::{Item, State};

/// The files that can be previewed: finished, with a path, and still on disk.
pub fn previewable<'a>(items: &'a [&Item], exists: &dyn Fn(&Path) -> bool) -> Vec<&'a Path> {
    items
        .iter()
        .filter(|i| i.state == State::Done)
        .filter_map(|i| i.path.as_deref())
        .filter(|p| exists(p))
        .collect()
}

/// Shows Quick Look for `files` (none: nothing happens).
pub fn show(files: &[PathBuf]) {
    if files.is_empty() {
        return;
    }
    let child = std::process::Command::new("/usr/bin/qlmanage")
        .arg("-p")
        .args(files)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    match child {
        // Reaped off the main thread so it does not linger as a zombie.
        Ok(mut c) => {
            std::thread::spawn(move || {
                let _ = c.wait();
            });
        }
        Err(e) => eprintln!("onyx: couldn't start Quick Look: {e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use url::Url;
    use uuid::Uuid;

    fn done(path: Option<&str>, state: State) -> Item {
        Item {
            id: Uuid::new_v4(),
            url: Url::parse("https://a.test/").unwrap(),
            name: "x".into(),
            path: path.map(PathBuf::from),
            received: 1,
            total: Some(1),
            state,
            started: 0.0,
            finished: None,
            private: false,
            quarantined: None,
        }
    }

    #[test]
    fn only_finished_files_that_exist_preview() {
        let a = done(Some("/tmp/a"), State::Done);
        let gone = done(Some("/tmp/gone"), State::Done);
        let running = done(Some("/tmp/r"), State::Running);
        let no_path = done(None, State::Done);
        let items = [&a, &gone, &running, &no_path];
        let got = previewable(&items, &|p| p != Path::new("/tmp/gone"));
        assert_eq!(got, [Path::new("/tmp/a")]);
    }
}
