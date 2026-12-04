//! Dev tasks: `cargo xtask bundle [--release]`, `cargo xtask run [--release] [-- args]`,
//! `cargo xtask frames [--app <path.app>] [--hitches] [--allow-60hz]`,
//! `cargo xtask bench --app <path.app> [--urls f] [--visible n] [--idle-secs s] [--runs n] [--cold]`.

mod bench;
mod bundle;
mod frames;
mod procs;

use anyhow::{Result, bail};
use std::process::Command;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let release = args
        .iter()
        .take_while(|a| *a != "--")
        .any(|a| a == "--release");
    let out = bundle::root().join("dist");
    match args.first().map(String::as_str) {
        Some("bundle") => {
            println!("{}", bundle::bundle(release, &out)?.display());
        }
        Some("run") => {
            let app = bundle::bundle(release, &out)?;
            let passthrough: Vec<&String> =
                args.iter().skip_while(|a| *a != "--").skip(1).collect();
            let status = Command::new(app.join("Contents/MacOS/onyx"))
                .args(passthrough)
                .status()?;
            std::process::exit(status.code().unwrap_or(1));
        }
        Some("bench") => bench::run(&args[1..])?,
        Some("frames") => frames::run(&args[1..], || bundle::bundle(release, &out))?,
        _ => bail!("usage: cargo xtask <bundle|run|bench|frames> [--release] [-- app args]"),
    }
    Ok(())
}
