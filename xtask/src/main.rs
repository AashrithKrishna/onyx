//! Dev and release tasks: `cargo xtask bundle [--release]`, `cargo xtask run [--release] [-- args]`,
//! `cargo xtask frames [--app <path.app>] [--hitches] [--allow-60hz]`,
//! `cargo xtask bench --app <path.app> [--urls f] [--visible n] [--idle-secs s] [--runs n] [--cold]`,
//! `cargo xtask release [--publish]`, `sign`, `verify-dr`, `signing-identity`, `sparkle`, `keys`,
//! `secrets`, `gate`, `notices`, `tabsim <trace.jsonl>|--synthetic`.

mod appcast;
mod bench;
mod bundle;
mod disk;
mod frames;
mod gate;
mod keys;
mod notices;
mod procs;
mod release;
mod secrets;
mod selftest;
mod sign;
mod sparkle;
mod version;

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
        Some("selftest") => selftest::run(&args[1..], || bundle::bundle(release, &out))?,
        Some("frames") => frames::run(&args[1..], || bundle::bundle(release, &out))?,
        Some("signing-identity") => sign::report_identity()?,
        Some("verify-dr") => match &args[1..] {
            [old, new] => {
                sign::verify_dr(old.as_ref(), new.as_ref())?;
                println!("designated requirements match");
            }
            _ => bail!("usage: cargo xtask verify-dr <old.app> <new.app>"),
        },
        Some("sign") => match &args[1..] {
            [app] => {
                let root = bundle::root();
                let id = sign::find_identity(None)?.unwrap_or_else(|| "-".into());
                let ents = root.join("crates/onyx-app-mac/resources/Onyx.entitlements");
                sign::sign_bundle(app.as_ref(), &id, &ents, None)?;
                sign::verify(app.as_ref())?;
                println!("signed {app} (identity: {id})");
            }
            _ => bail!("usage: cargo xtask sign <Onyx.app>"),
        },
        Some("secrets") => secrets::run()?,
        Some("sparkle") => sparkle::run()?,
        Some("keys") => keys::run(&args[1..])?,
        Some("release") => release::cli(&args[1..])?,
        Some("gate") => gate::run(&args[1..])?,
        Some("notices") => notices::run()?,
        Some("tabsim") => {
            let status = Command::new("cargo")
                .args([
                    "run",
                    "--release",
                    "-q",
                    "-p",
                    "onyx-browser",
                    "--bin",
                    "tabsim",
                    "--",
                ])
                .args(&args[1..])
                .status()?;
            std::process::exit(status.code().unwrap_or(1));
        }
        _ => bail!(
            "usage: cargo xtask <bundle|run|bench|frames|selftest|release|sign|verify-dr|signing-identity|sparkle|keys|secrets|gate|notices|tabsim> [--release] [-- app args]"
        ),
    }
    Ok(())
}
