//! `cargo xtask selftest [--out <dir>] [--timeout <secs>]`: builds the bundle, runs Onyx's hidden
//! `--self-test` mode on a fresh data folder (`ONYX_DATA_DIR`, never a fake `HOME`) and prints
//! what passed. The report and pictures land in `<dir>` (default `dist/selftest`). Exits
//! non-zero when a check fails or the run does not finish.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
pub struct Record {
    pub feature: String,
    pub check: String,
    pub result: String,
    pub detail: String,
    #[serde(default)]
    pub screenshot: Option<String>,
}

pub fn run(args: &[String], bundle: impl FnOnce() -> Result<PathBuf>) -> Result<()> {
    let mut out = super::bundle::root().join("dist/selftest");
    let mut timeout = 2400u64;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--out" => out = PathBuf::from(it.next().context("--out needs a folder")?),
            "--timeout" => timeout = it.next().context("--timeout needs seconds")?.parse()?,
            other => bail!("unknown argument {other}"),
        }
    }
    crate::disk::check_start()?;
    let app = bundle()?;
    std::fs::create_dir_all(&out)?;
    let data = std::env::temp_dir().join(format!("onyx-selftest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    std::fs::create_dir_all(&data)?;
    let report = out.join("report.json");
    let _ = std::fs::remove_file(&report);
    let mut child = Command::new(app.join("Contents/MacOS/onyx"))
        .env("ONYX_DATA_DIR", &data)
        .env("ONYX_NO_UPDATER", "1")
        .arg("--self-test")
        .arg(&report)
        .spawn()
        .context("starting Onyx")?;
    let start = Instant::now();
    let mut disk = crate::disk::Watch::new();
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break Some(s);
        }
        if let Err(e) = disk.poll() {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_dir_all(&data);
            return Err(e.context("self-test stopped; no report"));
        }
        if start.elapsed() > Duration::from_secs(timeout) {
            let _ = child.kill();
            break None;
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    let _ = std::fs::remove_dir_all(&data);
    let Some(status) = status else {
        bail!("self-test timed out after {timeout}s (the app was stopped); no report");
    };
    if !report.exists() {
        bail!(
            "Onyx exited ({status}) without writing {}",
            report.display()
        );
    }
    let records: Vec<Record> = serde_json::from_slice(&std::fs::read(&report)?)?;
    summarise(&records, &out);
    if records.iter().any(|r| r.result == "fail") {
        bail!("some self-test checks failed");
    }
    Ok(())
}

fn summarise(records: &[Record], out: &Path) {
    println!("{:<18} {:<46} {:<5} detail", "feature", "check", "");
    for r in records {
        let mark = match r.result.as_str() {
            "pass" => "PASS",
            "fail" => "FAIL",
            _ => "SKIP",
        };
        let detail: String = r.detail.chars().take(110).collect();
        println!("{:<18} {:<46} {mark} {detail}", r.feature, r.check);
        if let Some(shot) = &r.screenshot {
            println!("{:<18}   picture: {shot}", "");
        }
    }
    let n = |k: &str| records.iter().filter(|r| r.result == k).count();
    println!(
        "\n{} pass, {} fail, {} skip; report and pictures in {}",
        n("pass"),
        n("fail"),
        n("skip"),
        out.display()
    );
}
