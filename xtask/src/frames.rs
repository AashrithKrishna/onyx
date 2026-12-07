//! `cargo xtask frames [--app dist/Onyx.app] [--hitches] [--allow-60hz]`: the swipe frame test.
//!
//! Runs Onyx's hidden `--frame-test` mode in a throwaway data folder (`ONYX_DATA_DIR`, never a
//! fake `HOME`), then checks (a) the main thread's display-link cadence while the fingers are
//! down, the re-grab offsets and the "nothing happens mid-swipe" counters, and (b) with
//! `--hitches`, the compositor hitches `xctrace` records during the settle springs.
//! `--json <path>` also writes both verdicts for the release gate (see `gate.rs`).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

/// What the app writes.
#[derive(Debug, Clone, Deserialize)]
pub struct Log {
    pub max_fps: u32,
    pub low_power: bool,
    /// The display link's media time when the app started (to line up xctrace's times).
    #[serde(default)]
    pub started: f64,
    pub frames: Vec<Frame>,
    pub counters: Counters,
    #[serde(default)]
    pub offsets: Vec<f64>,
    #[serde(default)]
    pub regrabs: Vec<Regrab>,
    #[serde(default)]
    pub landings: Vec<Landing>,
    #[serde(default)]
    pub visible_windows: u32,
    #[serde(default)]
    pub switch_work_ms: Vec<f64>,
    #[serde(default = "yes")]
    pub pager_in_remaining_window: bool,
    #[serde(default)]
    pub cache_miss: Option<CacheMiss>,
    #[serde(default)]
    pub pages_made_after_swipes: u32,
    #[serde(default)]
    pub nearest_page_to_an_event_ms: Option<f64>,
    #[serde(default)]
    pub spare_footprints_mb: Vec<f64>,
    #[serde(default)]
    pub pieces: std::collections::BTreeMap<String, f64>,
    #[serde(default)]
    pub handoffs: u32,
    #[serde(default)]
    pub handoff_ended: u32,
}

/// The settle phase's budget: the main thread builds the new space while the spring runs on
/// the render server, so no one frame there may be stalled longer than this (ms) ...
fn yes() -> bool {
    true
}

pub const SETTLE_GAP_BUDGET_MS: f64 = 80.0;
/// ... and no single piece of switch work (one event's sidebar rebuild or page adoption) may take
/// longer than this (ms).
pub const SWITCH_WORK_BUDGET_MS: f64 = 50.0;

/// The background-cache miss check (see the frame test).
#[derive(Debug, Clone, Deserialize)]
pub struct CacheMiss {
    pub had_image_at_once: bool,
    pub has_image_after_worker: bool,
    pub main_decodes: usize,
    pub worker_decodes: usize,
}

impl CacheMiss {
    pub fn ok(&self) -> bool {
        !self.had_image_at_once && self.has_image_after_worker && self.main_decodes == 0
    }
}

/// Where a settle ended: was the new space's theme fully in place?
#[derive(Debug, Clone, Deserialize)]
pub struct Landing {
    pub settle_s: f64,
    pub switched: bool,
    pub backdrop_ready: bool,
    pub standin_alpha: f64,
    #[serde(default)]
    pub background_expected: bool,
    #[serde(default)]
    pub background_in_standin: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Frame {
    pub t: f64,
    pub phase: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Counters {
    pub layouts_during_motion: u32,
    pub webviews_created_during_motion: u32,
    pub webviews_attached_during_motion: u32,
    pub decodes_during_motion: u32,
    #[serde(default)]
    pub blank_neighbours: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Regrab {
    pub presented: f64,
    pub first_tracked: f64,
    pub delta: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    Pass,
    Fail(String),
    Skipped(String),
}

#[derive(Debug, Clone)]
pub struct FrameReport {
    pub refresh_hz: u32,
    pub track_frames: usize,
    pub late_frames: usize,
    pub worst_ms: f64,
    pub offset_jumps: usize,
    pub counters_ok: bool,
    /// Frames over the limit between lift and landing (the settle's own pace; info only).
    pub settle_late_frames: usize,
    /// Settles that landed on another space without its theme fully in place.
    pub theme_late: usize,
    /// The longest gap between two frames while settling, in ms.
    pub worst_settle_gap_ms: f64,
    /// The longest piece of switch work (ms).
    pub worst_switch_work_ms: f64,
    /// The longest lift-to-landing time, in ms.
    pub worst_settle_ms: f64,
    pub verdict: Verdict,
}

/// Part (a).
pub fn analyse(log: &Log, allow_60hz: bool) -> FrameReport {
    let hz = log.max_fps.max(1);
    let limit = 1.5 / f64::from(hz);
    let mut track_frames = 0;
    let mut late = 0;
    let mut worst: f64 = 0.0;
    let mut settle_late = 0;
    let mut worst_settle: f64 = 0.0;
    for pair in log.frames.windows(2) {
        let gap = pair[1].t - pair[0].t;
        // The frames with the fingers down count, and the first one after a lift (a swipe that
        // starts while the last one is still settling must track cleanly from its first frame).
        if pair[1].phase == "track" && matches!(pair[0].phase.as_str(), "track" | "settle") {
            track_frames += 1;
            worst = worst.max(gap);
            if gap > limit {
                late += 1;
            }
        } else if pair[0].phase == "settle" && pair[1].phase == "settle" {
            worst_settle = worst_settle.max(gap);
            if gap > limit {
                settle_late += 1;
            }
        }
    }
    let jumps = log
        .regrabs
        .iter()
        .filter(|r| (r.first_tracked - r.presented).abs() > r.delta.abs() + 1.0)
        .count();
    let theme_late = log
        .landings
        .iter()
        .filter(|l| {
            !l.backdrop_ready
                || (l.switched && l.standin_alpha < 0.98)
                // The theme's background image must already be on the stand-in that faded in.
                || (l.switched && l.background_expected && !l.background_in_standin)
        })
        .count();
    let worst_settle_ms = log.landings.iter().map(|l| l.settle_s).fold(0.0, f64::max) * 1000.0;
    let c = &log.counters;
    let counters_ok = c.layouts_during_motion == 0
        && c.webviews_created_during_motion == 0
        && c.webviews_attached_during_motion == 0
        && c.decodes_during_motion == 0
        && c.blank_neighbours == 0;
    let verdict = if log.low_power {
        Verdict::Skipped("Low Power Mode is on, which caps the frame rate".into())
    } else if hz < 120 && !allow_60hz {
        Verdict::Skipped(format!(
            "the screen runs at {hz} Hz; pass --allow-60hz for a provisional run"
        ))
    } else if log.nearest_page_to_an_event_ms.is_some_and(|ms| ms < 300.0) {
        Verdict::Fail(format!(
            "a page was made {:.0} ms after a scroll event (at least 300 ms)",
            log.nearest_page_to_an_event_ms.unwrap_or(0.0)
        ))
    } else if log.cache_miss.as_ref().is_some_and(|c| !c.ok()) {
        Verdict::Fail(format!(
            "background cache miss check failed: {:?}",
            log.cache_miss
        ))
    } else if !log.pager_in_remaining_window {
        Verdict::Fail("the pager was not moved to the window that remained".into())
    } else if log.handoffs != log.handoff_ended {
        Verdict::Fail(format!(
            "{} swipe(s) taken over after the page saw them, but the scroll view got {} Ended",
            log.handoffs, log.handoff_ended
        ))
    } else if log.visible_windows > 0 {
        Verdict::Fail(format!("{} window(s) were on screen", log.visible_windows))
    } else if track_frames == 0 {
        Verdict::Fail("no frames were recorded while the fingers were down".into())
    } else if late > 0 {
        Verdict::Fail(format!(
            "{late} frame(s) over {:.1} ms while tracking",
            limit * 1000.0
        ))
    } else if jumps > 0 {
        Verdict::Fail(format!("{jumps} re-grab(s) jumped"))
    } else if !counters_ok {
        Verdict::Fail(format!("work happened mid-swipe: {c:?}"))
    } else if worst_settle * 1000.0 > SETTLE_GAP_BUDGET_MS {
        Verdict::Fail(format!(
            "a frame was stalled {:.0} ms while settling (budget {SETTLE_GAP_BUDGET_MS} ms)",
            worst_settle * 1000.0
        ))
    } else if log
        .switch_work_ms
        .iter()
        .any(|&w| w > SWITCH_WORK_BUDGET_MS)
    {
        Verdict::Fail(format!(
            "switch work took over {SWITCH_WORK_BUDGET_MS} ms in one piece"
        ))
    } else if theme_late > 0 {
        Verdict::Fail(format!(
            "{theme_late} landing(s) without the new theme in place"
        ))
    } else {
        Verdict::Pass
    };
    FrameReport {
        refresh_hz: hz,
        track_frames,
        late_frames: late,
        worst_ms: worst * 1000.0,
        offset_jumps: jumps,
        counters_ok,
        settle_late_frames: settle_late,
        worst_settle_gap_ms: worst_settle * 1000.0,
        worst_switch_work_ms: log.switch_work_ms.iter().copied().fold(0.0, f64::max),
        theme_late,
        worst_settle_ms,
        verdict,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hitch {
    pub start_ns: u64,
    pub duration_ns: u64,
}

/// The `hitches` table from `xctrace export`. Values repeat as `<x ref="N"/>` pointing at an
/// earlier `<x id="N">value</x>`.
pub fn parse_hitches(xml: &str) -> Vec<Hitch> {
    let mut ids: std::collections::HashMap<String, u64> = Default::default();
    let mut out = Vec::new();
    for row in xml.split("<row>").skip(1) {
        let row = row.split("</row>").next().unwrap_or_default();
        let start = element(row, "start-time", &mut ids);
        let duration = element(row, "duration", &mut ids);
        if let (Some(start_ns), Some(duration_ns)) = (start, duration) {
            out.push(Hitch {
                start_ns,
                duration_ns,
            });
        }
    }
    out
}

fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let at = tag.find(&format!(" {name}=\""))? + name.len() + 3;
    tag[at..].split('"').next()
}

fn element(row: &str, name: &str, ids: &mut std::collections::HashMap<String, u64>) -> Option<u64> {
    let open = row.find(&format!("<{name}"))?;
    let rest = &row[open..];
    let tag_end = rest.find('>')?;
    let tag = &rest[..tag_end];
    if let Some(r) = attr(tag, "ref") {
        return ids.get(r).copied();
    }
    let value: u64 = rest[tag_end + 1..].split('<').next()?.trim().parse().ok()?;
    if let Some(id) = attr(tag, "id") {
        ids.insert(id.to_string(), value);
    }
    Some(value)
}

/// The settle windows (start, end) in the log's seconds.
fn settle_windows(log: &Log) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    let mut open: Option<(f64, f64)> = None;
    for f in &log.frames {
        match (&mut open, f.phase == "settle") {
            (Some(w), true) => w.1 = f.t,
            (None, true) => open = Some((f.t, f.t)),
            (Some(_), false) => out.extend(open.take()),
            (None, false) => {}
        }
    }
    out.extend(open);
    out
}

/// Part (b): any hitch that starts inside a settle fails. Returns the verdict and the hitch
/// time per second of settle (ms/s).
pub fn judge_hitches(log: &Log, hitches: &[Hitch]) -> (Verdict, f64) {
    let windows = settle_windows(log);
    let settle_secs: f64 = windows.iter().map(|(a, b)| b - a).sum();
    let inside: Vec<&Hitch> = hitches
        .iter()
        .filter(|h| {
            let t = log.started + h.start_ns as f64 / 1e9;
            windows.iter().any(|(a, b)| t >= *a && t <= *b)
        })
        .collect();
    let hitch_ms: f64 = inside.iter().map(|h| h.duration_ns as f64 / 1e6).sum();
    let ratio = if settle_secs > 0.0 {
        hitch_ms / settle_secs
    } else {
        0.0
    };
    let verdict = if inside.is_empty() {
        Verdict::Pass
    } else {
        Verdict::Fail(format!("{} hitch(es) during the settle", inside.len()))
    };
    (verdict, ratio)
}

const NO_XCTRACE: &str = "Skipped: part (b) needs full Xcode (xctrace). Install Xcode from the App Store, run sudo xcode-select -s /Applications/Xcode.app, then cargo xtask frames --hitches.";

/// Whether `xcrun -f xctrace` finds the tool; `probe` runs the command (a test swaps it).
fn xctrace_available(probe: impl Fn() -> bool) -> Verdict {
    if probe() {
        Verdict::Pass
    } else {
        Verdict::Skipped(NO_XCTRACE.into())
    }
}

fn has_xctrace() -> bool {
    Command::new("xcrun")
        .args(["-f", "xctrace"])
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Runs `cmd` with a timeout; kills it if it runs over.
fn run_with_timeout(mut cmd: Command, limit: Duration) -> Result<()> {
    let mut child = cmd.spawn().context("starting Onyx")?;
    let start = Instant::now();
    let mut disk = crate::disk::Watch::new();
    loop {
        if let Err(e) = disk.poll() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e.context("frame test stopped"));
        }
        if let Some(status) = child.try_wait()? {
            if !status.success() {
                bail!("Onyx's frame test exited with {status}");
            }
            return Ok(());
        }
        if start.elapsed() > limit {
            let _ = child.kill();
            bail!("Onyx's frame test took longer than {limit:?}");
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn read_log(path: &Path) -> Result<Log> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    Ok(serde_json::from_str(&text)?)
}

pub fn run(args: &[String], default_app: impl FnOnce() -> Result<PathBuf>) -> Result<()> {
    crate::disk::check_start()?;
    let flag = |f: &str| args.iter().any(|a| a == f);
    let app = match args.iter().position(|a| a == "--app") {
        Some(i) => PathBuf::from(args.get(i + 1).context("--app needs a path")?),
        None => default_app()?,
    };
    let exe = app.join("Contents/MacOS/onyx");
    let data = tempfile_dir()?;
    let log_path = data.join("frames.json");

    let mut cmd = Command::new(&exe);
    cmd.env("ONYX_DATA_DIR", data.join("data"))
        .args(["--frame-test", &log_path.to_string_lossy()]);
    run_with_timeout(cmd, Duration::from_secs(120))?;
    let log = read_log(&log_path)?;
    let report = analyse(&log, flag("--allow-60hz"));

    let mut hitches_line = "not run (pass --hitches)".to_string();
    let mut verdict_b = None;
    if flag("--hitches") {
        match xctrace_available(has_xctrace) {
            Verdict::Skipped(why) => {
                println!("{why}");
                hitches_line = "skipped (no xctrace)".into();
                verdict_b = Some(Verdict::Skipped(why));
            }
            _ => {
                let trace = data.join("swipe.trace");
                let log_b = data.join("frames-b.json");
                let mut rec = Command::new("xcrun");
                rec.args([
                    "xctrace",
                    "record",
                    "--template",
                    "Animation Hitches",
                    "--output",
                ])
                .arg(&trace)
                .args(["--env"])
                .arg(format!("ONYX_DATA_DIR={}", data.join("data-b").display()))
                .args(["--launch", "--"])
                .arg(&exe)
                .args(["--frame-test", &log_b.to_string_lossy()])
                .env("TMPDIR", data.join("tmp"));
                run_with_timeout(rec, Duration::from_secs(300))?;
                let out = Command::new("xcrun")
                    .args(["xctrace", "export", "--input"])
                    .arg(&trace)
                    .args(["--xpath", "/trace-toc/run/data/table[@schema=\"hitches\"]"])
                    .env("TMPDIR", data.join("tmp"))
                    .output()?;
                let hitches = parse_hitches(&String::from_utf8_lossy(&out.stdout));
                let (v, ratio) = judge_hitches(&read_log(&log_b)?, &hitches);
                hitches_line = format!("{} recorded, {ratio:.1} ms per s of settle", hitches.len());
                verdict_b = Some(v);
            }
        }
    }

    let c = &log.counters;
    println!(
        "refresh rate     {} Hz{}",
        report.refresh_hz,
        if log.low_power {
            " (Low Power Mode)"
        } else {
            ""
        }
    );
    println!("tracked frames   {}", report.track_frames);
    println!("late frames      {}", report.late_frames);
    println!("worst frame      {:.2} ms", report.worst_ms);
    println!("re-grab jumps    {}", report.offset_jumps);
    println!(
        "offsets tracked  {} ({} re-grabs)",
        log.offsets.len(),
        log.regrabs.len()
    );
    println!(
        "counters         {} - layouts {} / web views made {} / attached {} / decodes {} / blank neighbours {}",
        if report.counters_ok { "ok" } else { "NOT ZERO" },
        c.layouts_during_motion,
        c.webviews_created_during_motion,
        c.webviews_attached_during_motion,
        c.decodes_during_motion,
        c.blank_neighbours
    );
    println!(
        "settles          {} landed / {} theme not in place / worst lift-to-landing {:.0} ms",
        log.landings.len(),
        report.theme_late,
        report.worst_settle_ms,
    );
    println!(
        "settle budget    worst settle gap {:.0} ms (budget {SETTLE_GAP_BUDGET_MS}) / {} late settle frames / worst switch work {:.1} ms (budget {SWITCH_WORK_BUDGET_MS})",
        report.worst_settle_gap_ms, report.settle_late_frames, report.worst_switch_work_ms
    );
    let mut pieces: Vec<_> = log.pieces.iter().collect();
    pieces.sort_by(|a, b| b.1.total_cmp(a.1));
    println!(
        "spares           {} waiting, footprint {:?} MB each / {} page(s) made once swiping began, the nearest {} ms after an event",
        log.spare_footprints_mb.len(),
        log.spare_footprints_mb
            .iter()
            .map(|m| (m * 10.0).round() / 10.0)
            .collect::<Vec<_>>(),
        log.pages_made_after_swipes,
        log.nearest_page_to_an_event_ms
            .map_or("-".into(), |m| format!("{m:.0}")),
    );
    if let Some(c) = &log.cache_miss {
        println!(
            "cache miss       stand-in image at once {} / after the worker {} / main-thread decodes {} / worker decodes {}",
            c.had_image_at_once, c.has_image_after_worker, c.main_decodes, c.worker_decodes
        );
    }
    for (name, ms) in pieces.iter().take(5) {
        println!("  switch piece   {ms:6.1} ms  {name}");
    }
    println!("(b) hitches      {hitches_line}");
    println!("(a) verdict      {:?}", report.verdict);
    if let Some(v) = &verdict_b {
        println!("(b) verdict      {v:?}");
    }
    if let Some(i) = args.iter().position(|a| a == "--json") {
        let path = args.get(i + 1).context("--json needs a path")?;
        let rec = crate::gate::FramesJson {
            a: (&report.verdict).into(),
            b: verdict_b.as_ref().map(Into::into),
            hz: report.refresh_hz,
        };
        std::fs::write(path, serde_json::to_string_pretty(&rec)?)?;
    }
    let failed =
        matches!(report.verdict, Verdict::Fail(_)) || matches!(verdict_b, Some(Verdict::Fail(_)));
    drop(data);
    if failed {
        std::process::exit(1);
    }
    Ok(())
}

/// The run's scratch folder, removed when dropped, so a failed or timed-out run leaves nothing.
/// It also holds `tmp/`, which xctrace gets as its `TMPDIR`: Instruments writes `.ktrace` files
/// of several GB there, and they go with this folder.
struct Scratch(PathBuf);

impl std::ops::Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        // xctrace ignores TMPDIR for its raw recording: the system's ktrace writes
        // `instruments*.ktrace` (several GB) into the user's own temp folder. Remove them.
        for dir in user_temp_dirs() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if is_instruments_trace(&name) {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
    }
}

/// `$TMPDIR` and the per-user temp folder `getconf DARWIN_USER_TEMP_DIR` names.
fn user_temp_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![std::env::temp_dir()];
    if let Ok(out) = Command::new("getconf").arg("DARWIN_USER_TEMP_DIR").output() {
        let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !p.is_empty() {
            dirs.push(PathBuf::from(p));
        }
    }
    dirs
}

fn is_instruments_trace(name: &str) -> bool {
    name.starts_with("instruments") && name.ends_with(".ktrace")
}

fn tempfile_dir() -> Result<Scratch> {
    let dir = std::env::temp_dir().join(format!("onyx-frames-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("tmp"))?;
    Ok(Scratch(dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(phase: &str, start: f64, n: usize, step: f64) -> Vec<Frame> {
        (0..n)
            .map(|i| Frame {
                t: start + i as f64 * step,
                phase: phase.into(),
            })
            .collect()
    }

    fn log(frames: Vec<Frame>) -> Log {
        Log {
            max_fps: 120,
            low_power: false,
            started: 0.0,
            frames,
            counters: Counters::default(),
            offsets: Vec::new(),
            regrabs: Vec::new(),
            landings: Vec::new(),
            visible_windows: 0,
            switch_work_ms: Vec::new(),
            pager_in_remaining_window: true,
            cache_miss: None,
            pages_made_after_swipes: 0,
            nearest_page_to_an_event_ms: None,
            spare_footprints_mb: Vec::new(),
            pieces: Default::default(),
            handoffs: 0,
            handoff_ended: 0,
        }
    }

    #[test]
    fn recognises_instruments_traces() {
        assert!(is_instruments_trace("instrumentsF1a6U4.ktrace"));
        assert!(!is_instruments_trace("onyx-frames-1"));
        assert!(!is_instruments_trace("instruments.log"));
    }

    #[test]
    fn scratch_folder_goes_even_when_a_run_fails() {
        let path = {
            let s = tempfile_dir().unwrap();
            std::fs::write(s.join("tmp/big.ktrace"), b"x").unwrap();
            s.to_path_buf()
        };
        assert!(!path.exists());
    }

    const HZ120: f64 = 1.0 / 120.0;

    #[test]
    fn clean_log_passes() {
        let r = analyse(&log(frames("track", 0.0, 100, HZ120)), false);
        assert_eq!(r.verdict, Verdict::Pass);
        assert_eq!(r.track_frames, 99);
    }

    #[test]
    fn one_late_track_frame_fails() {
        let mut f = frames("track", 0.0, 10, HZ120);
        f.extend(frames("track", 9.0 * HZ120 + 0.013, 10, HZ120));
        let r = analyse(&log(f), false);
        assert_eq!(r.late_frames, 1);
        assert!(matches!(r.verdict, Verdict::Fail(_)));
    }

    #[test]
    fn late_settle_frame_is_not_part_a() {
        let mut f = frames("track", 0.0, 10, HZ120);
        f.extend(frames("settle", 1.0, 5, 0.05));
        assert_eq!(analyse(&log(f), false).verdict, Verdict::Pass);
    }

    #[test]
    fn a_background_image_that_pops_in_at_landing_fails() {
        let mut l = log(frames("track", 0.0, 10, HZ120));
        l.landings.push(Landing {
            settle_s: 0.2,
            switched: true,
            backdrop_ready: true,
            standin_alpha: 1.0,
            background_expected: true,
            background_in_standin: false,
        });
        assert_eq!(analyse(&l, false).theme_late, 1);
        l.landings[0].background_in_standin = true;
        assert_eq!(analyse(&l, false).theme_late, 0);
    }

    #[test]
    fn the_cache_miss_check_wants_the_image_after_the_worker_and_no_main_decode() {
        let ok = CacheMiss {
            had_image_at_once: false,
            has_image_after_worker: true,
            main_decodes: 0,
            worker_decodes: 1,
        };
        assert!(ok.ok());
        assert!(
            !CacheMiss {
                main_decodes: 1,
                ..ok.clone()
            }
            .ok()
        );
        assert!(
            !CacheMiss {
                has_image_after_worker: false,
                ..ok.clone()
            }
            .ok()
        );
        assert!(
            !CacheMiss {
                had_image_at_once: true,
                ..ok.clone()
            }
            .ok()
        );
        // (A decode already in flight is no new one: `worker_decodes` is for the report.)
        assert!(
            CacheMiss {
                worker_decodes: 0,
                ..ok
            }
            .ok()
        );
    }

    #[test]
    fn a_page_made_close_behind_a_swipe_fails() {
        let mut l = log(frames("track", 0.0, 10, HZ120));
        l.nearest_page_to_an_event_ms = Some(120.0);
        assert!(matches!(analyse(&l, false).verdict, Verdict::Fail(_)));
        l.nearest_page_to_an_event_ms = Some(340.0);
        assert_eq!(analyse(&l, false).verdict, Verdict::Pass);
    }

    #[test]
    fn a_pager_left_behind_in_a_closed_window_fails() {
        let mut l = log(frames("track", 0.0, 10, HZ120));
        l.pager_in_remaining_window = false;
        assert!(matches!(analyse(&l, false).verdict, Verdict::Fail(_)));
    }

    #[test]
    fn a_handoff_without_its_ended_fails() {
        let mut l = log(frames("track", 0.0, 10, HZ120));
        l.handoffs = 1;
        assert!(matches!(analyse(&l, false).verdict, Verdict::Fail(_)));
        l.handoff_ended = 1;
        assert_eq!(analyse(&l, false).verdict, Verdict::Pass);
    }

    #[test]
    fn a_window_on_screen_fails() {
        let mut l = log(frames("track", 0.0, 10, HZ120));
        l.visible_windows = 1;
        assert!(matches!(analyse(&l, false).verdict, Verdict::Fail(_)));
    }

    #[test]
    fn a_long_stall_while_settling_fails_the_settle_budget() {
        let mut f = frames("track", 0.0, 10, HZ120);
        f.extend(frames("settle", 1.0, 5, 0.1));
        let r = analyse(&log(f), false);
        assert!(r.worst_settle_gap_ms > SETTLE_GAP_BUDGET_MS);
        assert!(matches!(r.verdict, Verdict::Fail(_)));
    }

    #[test]
    fn heavy_switch_work_fails_its_budget() {
        let mut l = log(frames("track", 0.0, 10, HZ120));
        l.switch_work_ms = vec![12.0, SWITCH_WORK_BUDGET_MS + 1.0];
        let r = analyse(&l, false);
        assert!(r.worst_switch_work_ms > SWITCH_WORK_BUDGET_MS);
        assert!(matches!(r.verdict, Verdict::Fail(_)));
    }

    #[test]
    fn a_landing_without_its_theme_fails() {
        let mut l = log(frames("track", 0.0, 10, HZ120));
        l.landings.push(Landing {
            settle_s: 0.2,
            switched: true,
            backdrop_ready: true,
            standin_alpha: 0.5,
            background_expected: false,
            background_in_standin: false,
        });
        let r = analyse(&l, false);
        assert_eq!(r.theme_late, 1);
        assert!(matches!(r.verdict, Verdict::Fail(_)));
    }

    #[test]
    fn regrab_jump_fails() {
        let mut l = log(frames("track", 0.0, 10, HZ120));
        l.regrabs.push(Regrab {
            presented: 100.0,
            first_tracked: 110.0,
            delta: 6.0,
        });
        let r = analyse(&l, false);
        assert_eq!(r.offset_jumps, 1);
        assert!(matches!(r.verdict, Verdict::Fail(_)));
    }

    #[test]
    fn nonzero_counter_fails() {
        let mut l = log(frames("track", 0.0, 10, HZ120));
        l.counters.webviews_attached_during_motion = 1;
        let r = analyse(&l, false);
        assert!(!r.counters_ok);
        assert!(matches!(r.verdict, Verdict::Fail(_)));
    }

    #[test]
    fn sixty_hz_is_skipped_unless_allowed() {
        let mut l = log(frames("track", 0.0, 10, 1.0 / 60.0));
        l.max_fps = 60;
        assert!(matches!(analyse(&l, false).verdict, Verdict::Skipped(_)));
        assert_eq!(analyse(&l, true).verdict, Verdict::Pass);
    }

    #[test]
    fn low_power_is_skipped() {
        let mut l = log(frames("track", 0.0, 10, HZ120));
        l.low_power = true;
        assert!(matches!(analyse(&l, true).verdict, Verdict::Skipped(_)));
    }

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures")
                .join(name),
        )
        .unwrap()
    }

    #[test]
    fn parse_hitches_reads_fixture() {
        assert_eq!(
            parse_hitches(&fixture("hitches-two.xml")),
            vec![
                Hitch {
                    start_ns: 2_100_000_000,
                    duration_ns: 25_000_000
                },
                Hitch {
                    start_ns: 5_000_000_000,
                    duration_ns: 25_000_000
                },
            ]
        );
        assert!(parse_hitches(&fixture("hitches-clean.xml")).is_empty());
    }

    #[test]
    fn hitch_inside_settle_fails_and_outside_is_ignored() {
        let mut f = frames("track", 1.0, 10, HZ120);
        f.extend(frames("settle", 2.0, 50, HZ120));
        f.extend(frames("idle", 3.0, 10, HZ120));
        let l = log(f);
        let hitches = parse_hitches(&fixture("hitches-two.xml"));
        let (v, ratio) = judge_hitches(&l, &hitches);
        assert!(
            matches!(v, Verdict::Fail(_)),
            "the 2.1 s hitch is inside the settle"
        );
        assert!(ratio > 0.0);
        let (v, _) = judge_hitches(&l, &hitches[1..]);
        assert_eq!(v, Verdict::Pass, "the 5 s hitch is after it");
    }

    #[test]
    fn missing_xctrace_is_skipped_not_passed() {
        assert!(
            matches!(xctrace_available(|| false), Verdict::Skipped(s) if s.contains("full Xcode"))
        );
        assert_eq!(xctrace_available(|| true), Verdict::Pass);
    }
}
