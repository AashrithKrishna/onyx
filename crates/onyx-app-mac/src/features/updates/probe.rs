//! `onyx --delivery-probe write|read`: the delivery gate's Keychain check. After an update, the
//! item written before it must still read back with no Keychain prompt. Writes one generic
//! password item; needs `ONYX_DATA_DIR` set so it is never run by accident.

use security_framework::passwords::{get_generic_password, set_generic_password};

const SERVICE: &str = "io.github.aashrithkrishna.onyx.probe";
const ACCOUNT: &str = "delivery-probe";

#[derive(Debug, PartialEq, Eq)]
pub enum Mode {
    Write,
    Read,
}

/// `None` when `--delivery-probe` is absent; `Some(Err)` for a missing or unknown mode.
pub fn parse(args: &[String]) -> Option<Result<Mode, String>> {
    let i = args.iter().position(|a| a == "--delivery-probe")?;
    Some(match args.get(i + 1).map(String::as_str) {
        Some("write") => Ok(Mode::Write),
        Some("read") => Ok(Mode::Read),
        other => Err(format!("--delivery-probe needs `write` or `read`, got {other:?}")),
    })
}

/// Runs the probe and exits if the flag is present; returns `false` to carry on as normal.
pub fn run_if_requested() -> bool {
    let args: Vec<String> = std::env::args().collect();
    let Some(mode) = parse(&args) else {
        return false;
    };
    let mode = mode.unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    if !crate::data_dir_overridden() {
        eprintln!("--delivery-probe needs ONYX_DATA_DIR set");
        std::process::exit(2);
    }
    let result = match mode {
        Mode::Write => set_generic_password(SERVICE, ACCOUNT, b"probe"),
        Mode::Read => get_generic_password(SERVICE, ACCOUNT).map(|_| ()),
    };
    match result {
        Ok(()) => println!("ok"),
        Err(e) => {
            println!("{}", e.code());
            std::process::exit(1);
        }
    }
    std::process::exit(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parse_reads_the_mode() {
        assert_eq!(parse(&args(&["onyx"])), None);
        assert_eq!(parse(&args(&["onyx", "--delivery-probe", "read"])), Some(Ok(Mode::Read)));
        assert_eq!(parse(&args(&["onyx", "--delivery-probe", "write"])), Some(Ok(Mode::Write)));
        assert!(matches!(parse(&args(&["onyx", "--delivery-probe"])), Some(Err(_))));
        assert!(matches!(parse(&args(&["onyx", "--delivery-probe", "x"])), Some(Err(_))));
    }
}
