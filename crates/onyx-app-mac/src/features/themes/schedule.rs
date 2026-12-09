//! Theme schedules: per space, a light and a dark theme that follow the system's appearance, or
//! a day and a night theme that switch at set times. Kept in `theme-schedules.json` in the data
//! folder; a timer re-checks every 20 seconds, so a change applies live without a restart.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::Duration;

use dispatch2::{DispatchQueue, DispatchTime};
use objc2_app_kit::NSApplication;
use onyx_core::theme::SpaceTheme;
use onyx_core::theme::schedule::{MINUTES_PER_DAY, Mode, Schedule, Slot};
use uuid::Uuid;

use crate::context::AppContext;
use crate::features::window::look::is_dark;

const FILE: &str = "theme-schedules.json";
const TICK: Duration = Duration::from_secs(20);

/// Space id to its schedule.
pub type Schedules = BTreeMap<String, Schedule>;

/// Missing is empty; a file that exists but can't be read or parsed is an error.
pub fn try_load(data_dir: &Path) -> Result<Schedules, String> {
    match std::fs::read(data_dir.join(FILE)) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| e.to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Schedules::new()),
        Err(e) => Err(e.to_string()),
    }
}

/// Missing or unreadable is empty.
pub fn load(data_dir: &Path) -> Schedules {
    try_load(data_dir).unwrap_or_default()
}

thread_local! {
    /// The slot each scheduled space was last switched for. A tick only acts when the slot in
    /// force changes, so an Undo of the switch (or of a hand edit) isn't re-applied 20 s later.
    static LAST: RefCell<HashMap<Uuid, Slot>> = RefCell::default();
}

pub fn save(data_dir: &Path, all: &Schedules) -> std::io::Result<()> {
    let bytes = serde_json::to_vec_pretty(all).map_err(std::io::Error::other)?;
    let tmp = data_dir.join(format!("{FILE}.tmp"));
    std::fs::create_dir_all(data_dir)?;
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, data_dir.join(FILE))
}

pub fn get(data_dir: &Path, space: Uuid) -> Schedule {
    load(data_dir).remove(&space.to_string()).unwrap_or_default()
}

/// Stores `schedule` for `space`; an Off schedule with no themes is removed. The next
/// evaluation applies it.
pub fn set(data_dir: &Path, space: Uuid, schedule: Schedule) {
    LAST.with(|l| l.borrow_mut().remove(&space));
    store_schedule(data_dir, space, schedule);
}

fn store_schedule(data_dir: &Path, space: Uuid, schedule: Schedule) {
    let mut all = load(data_dir);
    if schedule.is_on() || schedule.first.is_some() || schedule.second.is_some() {
        all.insert(space.to_string(), schedule);
    } else {
        all.remove(&space.to_string());
    }
    if let Err(e) = save(data_dir, &all) {
        eprintln!("onyx: couldn't save theme schedules: {e}");
    }
}

/// Minutes after local midnight.
pub fn local_minutes() -> u32 {
    // SAFETY: `time` and `localtime_r` write only to the values passed in.
    unsafe {
        let now = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&now, &mut tm);
        (u32::try_from(tm.tm_hour).unwrap_or(0) * 60 + u32::try_from(tm.tm_min).unwrap_or(0))
            % MINUTES_PER_DAY
    }
}

fn system_dark(cx: &AppContext) -> bool {
    is_dark(&NSApplication::sharedApplication(cx.mtm).effectiveAppearance())
}

/// Switches every scheduled space to the theme its schedule wants at `now` (minutes after
/// midnight) with the system `dark`. A space whose editor is open is left alone until it
/// closes. Returns the spaces that changed.
pub fn evaluate_at(cx: &AppContext, now: u32, dark: bool) -> Vec<Uuid> {
    let editing = super::editing_space();
    let mut changed = Vec::new();
    for (id, schedule) in load(&cx.data_dir) {
        let Ok(space) = Uuid::parse_str(&id) else { continue };
        if editing == Some(space) {
            continue;
        }
        let Some(slot) = schedule.slot_at(now, dark) else {
            continue;
        };
        if LAST.with(|l| l.borrow().get(&space) == Some(&slot)) {
            continue;
        }
        let Some(theme) = schedule.theme(slot).cloned() else {
            continue;
        };
        LAST.with(|l| l.borrow_mut().insert(space, slot));
        let stored = cx
            .controller
            .borrow()
            .tree()
            .space(space)
            .map(|s| s.theme.clone());
        if stored.is_some_and(|s| s.as_ref() != Some(&theme))
            && cx
                .controller
                .borrow_mut()
                .set_space_theme_quietly(space, Some(theme))
                .is_ok()
        {
            changed.push(space);
        }
    }
    changed
}

/// [`evaluate_at`] with the real clock and appearance.
pub fn evaluate(cx: &AppContext) -> Vec<Uuid> {
    evaluate_at(cx, local_minutes(), system_dark(cx))
}

/// After the user edits a scheduled space's theme, the edit belongs to the slot in force, so
/// the next switch doesn't undo it.
pub fn note_edit(cx: &AppContext, space: Uuid, theme: &SpaceTheme) {
    note_edit_at(cx, space, theme, local_minutes(), system_dark(cx));
}

pub fn note_edit_at(cx: &AppContext, space: Uuid, theme: &SpaceTheme, now: u32, dark: bool) {
    let mut schedule = get(&cx.data_dir, space);
    if let Some(slot) = schedule.slot_at(now, dark) {
        schedule.set_theme(slot, theme.clone());
        store_schedule(&cx.data_dir, space, schedule);
    }
}

/// The slot in force for `space` now, if it is scheduled.
pub fn active_slot(cx: &AppContext, space: Uuid) -> Option<Slot> {
    get(&cx.data_dir, space).slot_at(local_minutes(), system_dark(cx))
}

/// Starts the timer (once per process).
pub fn start() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static STARTED: AtomicBool = AtomicBool::new(false);
    if !STARTED.swap(true, Ordering::SeqCst) {
        tick();
    }
}

fn tick() {
    let when = DispatchTime::try_from(TICK).unwrap_or(DispatchTime::NOW);
    let _ = DispatchQueue::main().after(when, || {
        if let Some(cx) = crate::context::context()
            && cx.controller.try_borrow_mut().is_ok()
        {
            evaluate(&cx);
        }
        tick();
    });
}

/// "Light" and "Dark" for a system schedule, "Day" and "Night" for set times.
pub fn slot_names(mode: Mode) -> (&'static str, &'static str) {
    match mode {
        Mode::Times => ("Day", "Night"),
        _ => ("Light", "Dark"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sidecar_round_trips_and_forgets_empty_schedules() {
        let dir = tempfile::tempdir().unwrap();
        let space = Uuid::new_v4();
        assert_eq!(get(dir.path(), space), Schedule::default());
        let s = Schedule {
            mode: Mode::Times,
            first: Some(SpaceTheme::default()),
            ..Schedule::default()
        };
        set(dir.path(), space, s.clone());
        assert_eq!(get(dir.path(), space), s);
        set(dir.path(), space, Schedule::default());
        assert!(load(dir.path()).is_empty());
        std::fs::write(dir.path().join(FILE), b"{nope").unwrap();
        assert!(load(dir.path()).is_empty());
    }

    #[test]
    fn slot_names_follow_the_mode() {
        assert_eq!(slot_names(Mode::System), ("Light", "Dark"));
        assert_eq!(slot_names(Mode::Times), ("Day", "Night"));
    }
}
