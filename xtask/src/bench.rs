//! `cargo xtask bench`: launch time and memory footprint of a bundled app.

use crate::procs::{self, Proc};
use anyhow::{Context, Result, bail};
use objc2_core_foundation::{CFDictionary, CFNumber, CFString};
use objc2_core_graphics::{
    CGWindowListCopyWindowInfo, CGWindowListOption, kCGNullWindowID, kCGWindowOwnerPID,
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

#[derive(Debug, Serialize, PartialEq)]
pub struct Summary {
    pub median_total: u64,
    pub spread_pct: f64,
    pub by_kind: BTreeMap<String, u64>,
}

fn total(s: &[Proc]) -> u64 {
    s.iter().map(|p| p.footprint).sum()
}

/// Median total across runs, spread as (max-min)/median in percent, and the per-process-name
/// breakdown of the median run. Panics-free: empty input gives zeros.
pub fn summarize(samples: &[Vec<Proc>]) -> Summary {
    let mut sorted: Vec<&Vec<Proc>> = samples.iter().collect();
    sorted.sort_by_key(|s| total(s));
    let Some(median) = sorted.get(sorted.len() / 2) else {
        return Summary {
            median_total: 0,
            spread_pct: 0.0,
            by_kind: BTreeMap::new(),
        };
    };
    let median_total = total(median);
    let (lo, hi) = (total(sorted[0]), total(sorted[sorted.len() - 1]));
    let spread_pct = if median_total == 0 {
        0.0
    } else {
        (hi - lo) as f64 / median_total as f64 * 100.0
    };
    let mut by_kind = BTreeMap::new();
    for p in median.iter() {
        *by_kind.entry(p.name.clone()).or_insert(0) += p.footprint;
    }
    Summary {
        median_total,
        spread_pct,
        by_kind,
    }
}

// `visible` is recorded as scenario metadata only: `open` cannot control how many tabs are on screen.
struct Opts {
    app: PathBuf,
    urls: Option<PathBuf>,
    visible: u32,
    idle_secs: u64,
    runs: u32,
    cold: bool,
}

fn parse(args: &[String]) -> Result<Opts> {
    let mut o = Opts {
        app: PathBuf::new(),
        urls: None,
        visible: 3,
        idle_secs: 900,
        runs: 3,
        cold: false,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = |name: &str| it.next().with_context(|| format!("{name} needs a value"));
        match a.as_str() {
            "--app" => o.app = val(a)?.into(),
            "--urls" => o.urls = Some(val(a)?.into()),
            "--visible" => o.visible = val(a)?.parse()?,
            "--idle-secs" => o.idle_secs = val(a)?.parse()?,
            "--runs" => o.runs = val(a)?.parse()?,
            "--cold" => o.cold = true,
            other => bail!("unknown bench option: {other}"),
        }
    }
    Ok(o)
}

fn plist_key(app: &Path, key: &str) -> Result<String> {
    let out = Command::new("defaults")
        .arg("read")
        .arg(app.join("Contents/Info"))
        .arg(key)
        .output()?;
    if !out.status.success() {
        bail!("{} has no {key}", app.display());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn pid_of(exe: &str) -> Option<i32> {
    let out = Command::new("pgrep").args(["-x", exe]).output().ok()?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()?
        .trim()
        .parse()
        .ok()
}

/// True if an on-screen window owned by `pid` exists.
fn has_window(pid: i32) -> bool {
    let Some(list) =
        CGWindowListCopyWindowInfo(CGWindowListOption::OptionOnScreenOnly, kCGNullWindowID)
    else {
        return false;
    };
    (0..list.count()).any(|i| {
        // SAFETY: CGWindowListCopyWindowInfo returns an array of CFDictionary; i is in range.
        let dict = unsafe { list.value_at_index(i) } as *const CFDictionary;
        if dict.is_null() {
            return false;
        }
        // SAFETY: `dict` is non-null and kept alive by `list`; the key is a CFString constant.
        let owner = unsafe {
            (*dict).value(kCGWindowOwnerPID as *const CFString as *const std::ffi::c_void)
        } as *const CFNumber;
        // SAFETY: kCGWindowOwnerPID values are CFNumbers; null is checked first.
        !owner.is_null() && unsafe { &*owner }.as_i32() == Some(pid)
    })
}

fn quit(bundle_id: &str, exe: &str) -> Result<()> {
    let _ = Command::new("osascript")
        .args(["-e", &format!("quit app id \"{bundle_id}\"")])
        .status();
    for _ in 0..100 {
        if pid_of(exe).is_none() {
            // LaunchServices lags behind process exit; reopening too soon fails with -600.
            std::thread::sleep(Duration::from_secs(3));
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    bail!("{exe} did not quit within 10 s")
}

fn purge() -> bool {
    Command::new("sudo")
        .args(["-n", "purge"])
        .status()
        .is_ok_and(|s| s.success())
}

/// PIDs of the Onyx copies this bench started, so they can be quit when the bench ends for any
/// reason: `open` parents them to launchd, so nothing else would.
static STARTED: [std::sync::atomic::AtomicI32; 8] =
    [const { std::sync::atomic::AtomicI32::new(0) }; 8];

fn track(pid: i32) {
    use std::sync::atomic::Ordering::SeqCst;
    for slot in &STARTED {
        if slot.compare_exchange(0, pid, SeqCst, SeqCst).is_ok() {
            return;
        }
    }
}

fn untrack(pid: i32) {
    use std::sync::atomic::Ordering::SeqCst;
    for slot in &STARTED {
        let _ = slot.compare_exchange(pid, 0, SeqCst, SeqCst);
    }
}

/// SIGTERM to every tracked copy (it saves, then quits). Only atomics and `kill`, so it is safe
/// in a signal handler.
extern "C" fn quit_started() {
    for slot in &STARTED {
        let pid = slot.swap(0, std::sync::atomic::Ordering::SeqCst);
        if pid > 0 {
            // SAFETY: plain kill(2) on a PID this bench started.
            unsafe { libc::kill(pid, libc::SIGTERM) };
        }
    }
}

extern "C" fn on_signal(sig: libc::c_int) {
    quit_started();
    // SAFETY: `_exit` is async-signal-safe; 128 + signal is the shell's convention.
    unsafe { libc::_exit(128 + sig) };
}

/// Quit the tracked copies when the bench exits or is told to (SIGTERM, SIGINT, SIGHUP).
fn guard_started_apps() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // SAFETY: registering plain `extern "C"` functions; the handler uses only async-signal-safe calls.
        unsafe {
            libc::atexit(quit_started);
            for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
                libc::signal(sig, on_signal as *const () as libc::sighandler_t);
            }
        }
    });
}

/// Onyx runs are sandboxed: the bench starts its own instance with `ONYX_DATA_DIR` set to a
/// scratch folder (never the user's data dir; `HOME` is left alone), tracks that PID, and
/// stops only it.
struct Sandbox {
    data: PathBuf,
    exe: PathBuf,
}

impl Sandbox {
    fn new(app: &Path, exe: &str) -> Result<Sandbox> {
        let data = std::env::var_os("ONYX_DATA_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .context("set ONYX_DATA_DIR to a scratch folder to bench Onyx")?;
        Self::with_data(data, app, exe)
    }

    fn with_data(data: PathBuf, app: &Path, exe: &str) -> Result<Sandbox> {
        let real = real_home()
            .context("can't tell where your real home is; refusing to touch Onyx data")?
            .join("Library/Application Support/Onyx");
        let overlaps = |a: &Path, b: &Path| a.starts_with(b) || b.starts_with(a);
        // Checked before creating anything, then again on resolved paths (symlinks).
        if overlaps(&data, &real) {
            bail!("refusing to bench Onyx against your real data: point ONYX_DATA_DIR elsewhere");
        }
        guard_started_apps();
        std::fs::create_dir_all(&data)?;
        let resolved = std::fs::canonicalize(&data)?;
        let real = std::fs::canonicalize(&real).unwrap_or(real);
        if overlaps(&resolved, &real) {
            bail!("refusing to bench Onyx against your real data: point ONYX_DATA_DIR elsewhere");
        }
        Ok(Sandbox {
            data: resolved,
            exe: app.join("Contents/MacOS").join(exe),
        })
    }

    fn data(&self) -> PathBuf {
        self.data.clone()
    }

    /// Tabs and page caches from the last run go; settings and favicons stay.
    fn reset(&self) -> Result<()> {
        for dir in ["Tabs", "Pages"] {
            let path = self.data().join(dir);
            if path.exists() {
                std::fs::remove_dir_all(&path)?;
            }
        }
        Ok(())
    }

    fn pids(&self) -> Vec<i32> {
        let out = Command::new("pgrep").arg("-f").arg(&self.exe).output();
        out.map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter_map(|l| l.trim().parse().ok())
                .collect()
        })
        .unwrap_or_default()
    }

    fn log(&self) -> PathBuf {
        self.data.join("onyx-bench-stderr.log")
    }

    /// Launches through LaunchServices (so WebKit's helpers count as the app's) and returns
    /// the new instance's PID.
    fn launch(&self, app: &Path) -> Result<i32> {
        let before = self.pids();
        let _ = std::fs::remove_file(self.log());
        // Hidden and in the background: never on the screen of whoever is using the Mac.
        let ok = Command::new("open")
            .args(["-g", "-j", "-n", "-a"])
            .arg(app)
            .arg("--env")
            .arg(format!("ONYX_DATA_DIR={}", self.data.display()))
            .args(["--env", "ONYX_HEADLESS=1"])
            .args(["--env", "ONYX_REPORT_LAUNCH=1", "--stderr"])
            .arg(self.log())
            .status()?
            .success();
        if !ok {
            bail!("open -n {} failed", app.display());
        }
        for _ in 0..600 {
            if let Some(pid) = self.pids().into_iter().find(|p| !before.contains(p)) {
                track(pid);
                return Ok(pid);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        bail!("Onyx did not start within 6 s")
    }

    /// Opens a URL in the running instance, as another app would: a second launch forwards it.
    fn open_url(&self, url: &str) -> Result<()> {
        let status = Command::new(&self.exe)
            .env("ONYX_DATA_DIR", &self.data)
            .env("ONYX_HEADLESS", "1")
            .arg(url)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()?;
        if !status.success() {
            bail!("forwarding {url} to Onyx failed ({status})");
        }
        Ok(())
    }

    /// SIGTERM quits Onyx like Cmd-Q (it saves first).
    fn stop(&self, pid: i32) -> Result<()> {
        untrack(pid);
        // SAFETY: plain kill(2) on a PID this bench started.
        unsafe { libc::kill(pid, libc::SIGTERM) };
        // Quitting with 30 live pages takes a few seconds of WebKit teardown.
        for _ in 0..600 {
            if footprint_alive(pid) {
                std::thread::sleep(Duration::from_millis(50));
            } else {
                // LaunchServices lags behind process exit; reopening at once can stall.
                std::thread::sleep(Duration::from_secs(3));
                return Ok(());
            }
        }
        bail!("Onyx (pid {pid}) did not quit within 30 s")
    }
}

fn footprint_alive(pid: i32) -> bool {
    procs::footprint(pid).is_some()
}

fn real_home() -> Option<PathBuf> {
    // SAFETY: getpwuid returns a pointer into static storage or null; read before any other call.
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if pw.is_null() || (*pw).pw_dir.is_null() {
            return None;
        }
        let dir = std::ffi::CStr::from_ptr((*pw).pw_dir);
        Some(PathBuf::from(dir.to_string_lossy().into_owned()))
    }
}

impl Sandbox {
    /// Onyx reports its own first frame (exec → committed frame), which works even when the
    /// window opens on a Space that isn't on screen. Returns (ms since `start`, ms since exec).
    fn wait_for_first_frame(&self, start: Instant) -> Result<(u128, u128)> {
        loop {
            let log = std::fs::read_to_string(self.log()).unwrap_or_default();
            let ms = log.lines().find_map(|l| {
                l.strip_prefix("onyx: first frame ")?
                    .strip_suffix(" ms after launch")?
                    .parse()
                    .ok()
            });
            if let Some(ms) = ms {
                return Ok((start.elapsed().as_millis(), ms));
            }
            if start.elapsed() > Duration::from_secs(60) {
                bail!("Onyx reported no first frame within 60 s");
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[derive(Serialize)]
struct RunResult {
    launch_ms: u128,
    #[serde(skip_serializing_if = "Option::is_none")]
    exec_to_window_ms: Option<u128>,
    samples: Vec<Vec<ProcOut>>,
    summary: Summary,
}

#[derive(Serialize)]
struct ProcOut {
    pid: i32,
    name: String,
    footprint: u64,
}

fn today() -> String {
    let out = Command::new("date").arg("+%Y-%m-%d").output().ok();
    out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_default()
}

/// Entry point. Exit code 2 if the app isn't found.
pub fn run(args: &[String]) -> Result<()> {
    let o = parse(args)?;
    crate::disk::check_start()?;
    let mut disk = crate::disk::Watch::new();
    if o.app.as_os_str().is_empty() || !o.app.exists() {
        eprintln!("app not found: {}", o.app.display());
        std::process::exit(2);
    }
    let bundle_id = plist_key(&o.app, "CFBundleIdentifier")?;
    let exe = plist_key(&o.app, "CFBundleExecutable")?;
    let urls: Vec<String> = match &o.urls {
        Some(p) => std::fs::read_to_string(p)
            .with_context(|| format!("reading {}", p.display()))?
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(String::from)
            .collect(),
        None => vec![],
    };

    let sandbox = if bundle_id == crate::bundle::BUNDLE_ID {
        Some(Sandbox::new(&o.app, &exe)?)
    } else {
        None
    };
    let mut cold = o.cold;
    let mut runs = vec![];
    for n in 0..o.runs {
        eprintln!("run {}/{}", n + 1, o.runs);
        disk.poll().context("benchmark stopped between runs")?;
        if sandbox.is_none() {
            quit(&bundle_id, &exe)?;
        }
        if o.cold && !purge() {
            eprintln!("warning: sudo purge unavailable; recording cold=false");
            cold = false;
        }
        if let Some(sb) = &sandbox {
            sb.reset()?;
            let start = Instant::now();
            let pid = sb.launch(&o.app)?;
            // Stop our instance whatever happens, keeping the first error.
            let result = (|| {
                let (launch_ms, exec_ms) = sb.wait_for_first_frame(start)?;
                for url in &urls {
                    sb.open_url(url)?;
                }
                let mut run = sample_run(pid, launch_ms, o.idle_secs)?;
                run.exec_to_window_ms = Some(exec_ms);
                Ok::<_, anyhow::Error>(run)
            })();
            let stopped = sb.stop(pid);
            runs.push(result?);
            stopped?;
            continue;
        }
        let start = Instant::now();
        let mut opened = false;
        for _ in 0..5 {
            if Command::new("open")
                .arg("-a")
                .arg(&o.app)
                .status()?
                .success()
            {
                opened = true;
                break;
            }
            std::thread::sleep(Duration::from_secs(2));
        }
        if !opened {
            bail!("open -a {} failed 5 times", o.app.display());
        }
        let launch_ms = loop {
            if let Some(pid) = pid_of(&exe)
                && has_window(pid)
            {
                break start.elapsed().as_millis();
            }
            if start.elapsed() > Duration::from_secs(60) {
                bail!("no window appeared within 60 s");
            }
            disk.poll().context("benchmark stopped")?;
            std::thread::sleep(Duration::from_millis(10));
        };
        let pid = pid_of(&exe).context("app exited after launch")?;
        for url in &urls {
            Command::new("open")
                .arg("-a")
                .arg(&o.app)
                .arg(url)
                .status()?;
        }
        runs.push(sample_run(pid, launch_ms, o.idle_secs)?);
    }
    // Onyx: launches with the last run's tabs restored (snapshot-first path), no URLs.
    let mut restored_launch_ms = vec![];
    match &sandbox {
        Some(sb) => {
            for _ in 0..o.runs {
                let start = Instant::now();
                let pid = sb.launch(&o.app)?;
                let frame = sb.wait_for_first_frame(start);
                if frame.is_ok() {
                    std::thread::sleep(Duration::from_secs(3));
                }
                let stopped = sb.stop(pid);
                restored_launch_ms.push(frame?);
                stopped?;
            }
        }
        None => quit(&bundle_id, &exe)?,
    }

    let per_run: Vec<Vec<Proc>> = runs
        .iter()
        .map(|r| {
            // The run's median-total sample stands in for the run.
            let mut s: Vec<&Vec<ProcOut>> = r.samples.iter().collect();
            s.sort_by_key(|v| v.iter().map(|p| p.footprint).sum::<u64>());
            s[s.len() / 2]
                .iter()
                .map(|p| Proc {
                    pid: p.pid,
                    name: p.name.clone(),
                    footprint: p.footprint,
                })
                .collect()
        })
        .collect();
    let overall = summarize(&per_run);
    let name = o
        .app
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let scenario = format!(
        "visible{}-idle{}s{}",
        o.visible,
        o.idle_secs,
        if cold { "-cold" } else { "" }
    );
    let dir = crate::bundle::root().join("bench/results");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{}-{name}-{scenario}.json", today()));
    let doc = serde_json::json!({
        "app": o.app, "bundle_id": bundle_id, "scenario": scenario, "cold": cold,
        "visible": o.visible, "idle_secs": o.idle_secs, "urls": urls.len(),
        "summary": overall, "runs": runs, "restored_launch_ms": restored_launch_ms,
    });
    std::fs::write(&path, serde_json::to_string_pretty(&doc)?)?;
    println!("{}", path.display());
    Ok(())
}

/// Idles, then takes five samples 2 s apart of the app and its helpers.
fn sample_run(pid: i32, launch_ms: u128, idle_secs: u64) -> Result<RunResult> {
    std::thread::sleep(Duration::from_secs(idle_secs));
    let mut samples = vec![];
    for i in 0..5 {
        if i > 0 {
            std::thread::sleep(Duration::from_secs(2));
        }
        let fam = procs::family(pid);
        if fam.is_empty() {
            bail!("app (pid {pid}) exited during sampling");
        }
        samples.push(fam);
    }
    let summary = summarize(&samples);
    let samples = samples
        .into_iter()
        .map(|s| {
            s.into_iter()
                .map(|p| ProcOut {
                    pid: p.pid,
                    name: p.name,
                    footprint: p.footprint,
                })
                .collect()
        })
        .collect();
    Ok(RunResult {
        launch_ms,
        exec_to_window_ms: None,
        samples,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_of(total: u64) -> Vec<Proc> {
        vec![Proc {
            pid: 1,
            name: "app".into(),
            footprint: total,
        }]
    }

    #[test]
    fn started_apps_are_quit_on_exit_signals() {
        // A stand-in "Onyx": a sleeping child. quit_started must SIGTERM it.
        let mut child = Command::new("sleep").arg("30").spawn().unwrap();
        track(child.id() as i32);
        quit_started();
        let status = child.wait().unwrap();
        assert!(!status.success(), "the child was terminated: {status}");
        untrack(child.id() as i32);
    }

    #[test]
    fn sandbox_refuses_the_real_data_dir() {
        let app = Path::new("/Applications/Onyx.app");
        let real = real_home()
            .unwrap()
            .join("Library/Application Support/Onyx");
        assert!(Sandbox::with_data(real.clone(), app, "onyx").is_err());
        assert!(Sandbox::with_data(real.join("Tabs"), app, "onyx").is_err());
        let tmp = tempfile::tempdir().unwrap();
        let sb = Sandbox::with_data(tmp.path().join("d"), app, "onyx").unwrap();
        assert!(sb.data().ends_with("d"));
        // A symlink to the real data dir is the real data dir.
        if real.exists() {
            let link = tmp.path().join("link");
            std::os::unix::fs::symlink(&real, &link).unwrap();
            assert!(Sandbox::with_data(link, app, "onyx").is_err());
        }
    }

    #[test]
    fn summarize_reports_median_and_spread() {
        const MB: u64 = 1_000_000;
        let s = summarize(&[run_of(100 * MB), run_of(104 * MB), run_of(98 * MB)]);
        assert_eq!(s.median_total, 100 * MB);
        assert!((s.spread_pct - 6.0).abs() < 0.1, "{}", s.spread_pct);
    }
}
