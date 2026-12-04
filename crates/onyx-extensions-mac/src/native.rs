//! Native messaging hosts: which host an extension may reach, and the message framing.
//!
//! Rules (technical-plan §4b): only known hosts (Bitwarden, 1Password), found through a host
//! manifest that names the calling extension, whose binary is signed by the expected team.

use std::fmt;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

pub struct KnownHost {
    pub name: &'static str,
    pub team_id: &'static str,
}

pub const KNOWN_HOSTS: &[KnownHost] = &[
    KnownHost {
        name: "com.8bit.bitwarden",
        team_id: "LTZ2PFU5D6",
    },
    KnownHost {
        name: "com.1password.1password",
        team_id: "2BUA8C4S2C",
    },
];

/// Chrome caps host-to-browser messages at 1 MB.
pub const MAX_MESSAGE: usize = 1024 * 1024;

const BROWSER_DIRS: &[&str] = &[
    "Onyx",
    "Google/Chrome",
    "Chromium",
    "Microsoft Edge",
    "BraveSoftware/Brave-Browser",
    "Vivaldi",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    pub manifest: PathBuf,
    pub binary: PathBuf,
    pub team_id: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostError {
    /// Not a host Onyx talks to.
    Unknown,
    InvalidName,
    NotFound,
    /// Manifests exist but none lists the calling extension.
    NotAllowed,
    BadBinary(PathBuf),
    /// The binary isn't signed by the host's team.
    Signature(PathBuf),
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown => write!(f, "not a known native messaging host"),
            Self::InvalidName => write!(f, "invalid host name"),
            Self::NotFound => write!(f, "no host manifest installed"),
            Self::NotAllowed => write!(f, "host manifest doesn't allow this extension"),
            Self::BadBinary(p) => write!(f, "host binary refused: {}", p.display()),
            Self::Signature(p) => write!(f, "host binary not signed by its team: {}", p.display()),
        }
    }
}

/// Dot-separated lowercase alphanumerics and underscores. This also keeps the manifest file name
/// from escaping the host folders.
pub fn valid_host_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !name.contains("..")
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.')
}

/// Host manifest folders, the user's first, then the system's.
pub fn manifest_dirs(home: &Path) -> Vec<PathBuf> {
    let user = home.join("Library/Application Support");
    let system = Path::new("/Library/Application Support");
    [user.as_path(), system]
        .iter()
        .flat_map(|base| {
            BROWSER_DIRS
                .iter()
                .map(move |d| base.join(d).join("NativeMessagingHosts"))
        })
        .collect()
}

fn allowed_prefixes(home: &Path) -> Vec<PathBuf> {
    vec![
        PathBuf::from("/Applications"),
        home.join("Library"),
        PathBuf::from("/Library"),
        PathBuf::from("/usr/local"),
        PathBuf::from("/opt"),
    ]
}

/// The host manifest for `host` that lets `caller_origin` (`chrome-extension://<id>/`) in, with
/// its binary checked for place, but not yet for signature.
pub fn find_host(host: &str, caller_origin: &str, dirs: &[PathBuf]) -> Result<Host, HostError> {
    let home = std::env::home_dir().unwrap_or_default();
    find_host_in(host, caller_origin, dirs, &allowed_prefixes(&home))
}

pub(crate) fn find_host_in(
    host: &str,
    caller_origin: &str,
    dirs: &[PathBuf],
    prefixes: &[PathBuf],
) -> Result<Host, HostError> {
    if !valid_host_name(host) {
        return Err(HostError::InvalidName);
    }
    let known = KNOWN_HOSTS
        .iter()
        .find(|k| k.name == host)
        .ok_or(HostError::Unknown)?;
    let mut last = HostError::NotFound;
    for dir in dirs {
        let manifest = dir.join(format!("{host}.json"));
        let Ok(bytes) = std::fs::read(&manifest) else {
            continue;
        };
        let Ok(json) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        let path = json["path"].as_str().unwrap_or_default();
        if json["name"].as_str() != Some(host)
            || json["type"].as_str().unwrap_or("stdio") != "stdio"
            || !path.starts_with('/')
        {
            continue;
        }
        let allowed = json["allowed_origins"]
            .as_array()
            .is_some_and(|o| o.iter().any(|v| v.as_str() == Some(caller_origin)));
        if !allowed {
            last = HostError::NotAllowed;
            continue;
        }
        let binary = match Path::new(path).canonicalize() {
            Ok(b) if usable_binary(&b, prefixes) => b,
            _ => {
                last = HostError::BadBinary(PathBuf::from(path));
                continue;
            }
        };
        return Ok(Host {
            manifest,
            binary,
            team_id: known.team_id,
        });
    }
    Err(last)
}

fn usable_binary(binary: &Path, prefixes: &[PathBuf]) -> bool {
    use std::os::unix::fs::PermissionsExt;
    prefixes.iter().any(|p| binary.starts_with(p))
        && std::fs::metadata(binary)
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Is `binary` validly signed, by a certificate Apple issued to `team_id`? Covers Developer ID
/// and Mac App Store builds.
pub fn signed_by_team(binary: &Path, team_id: &str) -> bool {
    // Team IDs are 10 uppercase alphanumerics; anything else could break the requirement string.
    team_id.len() == 10
        && team_id
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        && satisfies(
            binary,
            &format!("anchor apple generic and certificate leaf[subject.OU] = \"{team_id}\""),
        )
}

pub(crate) fn satisfies(binary: &Path, requirement: &str) -> bool {
    Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict", &format!("-R={requirement}")])
        .arg(binary)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// `find_host` in the standard folders, then the signature check. Blocking (spawns codesign).
pub fn resolve(host: &str, extension_id: &str) -> Result<Host, HostError> {
    let home = std::env::home_dir().unwrap_or_default();
    let found = find_host(
        host,
        &format!("chrome-extension://{extension_id}/"),
        &manifest_dirs(&home),
    )?;
    if signed_by_team(&found.binary, found.team_id) {
        Ok(found)
    } else {
        Err(HostError::Signature(found.binary))
    }
}

/// A message as the host reads it: 4-byte native-endian length, then the UTF-8 JSON.
pub fn frame(json: &[u8]) -> Vec<u8> {
    let mut out = (json.len() as u32).to_ne_bytes().to_vec();
    out.extend_from_slice(json);
    out
}

/// The next message from a host, or `None` at a clean end of stream.
pub fn read_frame(r: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    match r.read_exact(&mut len) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_ne_bytes(len) as usize;
    if len > MAX_MESSAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "host message over 1 MB",
        ));
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body)?;
    Ok(Some(body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const BW: &str = "com.8bit.bitwarden";
    const ORIGIN: &str = "chrome-extension://nngceckbapebfimnlniiiahkandclblb/";

    struct Fixture {
        dir: tempfile::TempDir,
    }

    impl Fixture {
        fn new() -> Self {
            Fixture {
                dir: tempfile::tempdir().unwrap(),
            }
        }
        fn root(&self) -> PathBuf {
            self.dir.path().canonicalize().unwrap()
        }
        fn hosts(&self) -> PathBuf {
            let d = self.root().join("hosts");
            std::fs::create_dir_all(&d).unwrap();
            d
        }
        fn binary(&self) -> PathBuf {
            let b = self.root().join("apps/desktop_proxy");
            std::fs::create_dir_all(b.parent().unwrap()).unwrap();
            std::fs::write(&b, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&b, std::fs::Permissions::from_mode(0o755)).unwrap();
            b
        }
        fn manifest(&self, json: Value) {
            std::fs::write(self.hosts().join(format!("{BW}.json")), json.to_string()).unwrap();
        }
        fn find(&self) -> Result<Host, HostError> {
            find_host_in(BW, ORIGIN, &[self.hosts()], &[self.root().join("apps")])
        }
    }

    fn manifest(path: &Path) -> Value {
        serde_json::json!({
            "name": BW, "type": "stdio", "path": path,
            "allowed_origins": [ORIGIN]
        })
    }

    #[test]
    fn finds_allowed_host() {
        let f = Fixture::new();
        let bin = f.binary();
        f.manifest(manifest(&bin));
        let host = f.find().unwrap();
        assert_eq!((host.binary, host.team_id), (bin, "LTZ2PFU5D6"));
    }

    #[test]
    fn rejects_unknown_host_name() {
        assert_eq!(
            find_host_in("com.evil.host", ORIGIN, &[], &[]),
            Err(HostError::Unknown)
        );
    }

    #[test]
    fn rejects_dotdot_and_uppercase() {
        for bad in [
            "../com.8bit.bitwarden",
            "com..x",
            "Com.8bit.bitwarden",
            ".x",
            "a/b",
            "",
        ] {
            assert!(!valid_host_name(bad), "{bad}");
            assert_eq!(
                find_host_in(bad, ORIGIN, &[], &[]),
                Err(HostError::InvalidName)
            );
        }
        assert!(valid_host_name(BW));
    }

    #[test]
    fn missing_manifest_is_not_found() {
        let f = Fixture::new();
        assert_eq!(f.find(), Err(HostError::NotFound));
    }

    #[test]
    fn origin_not_listed_is_not_allowed() {
        let f = Fixture::new();
        let mut m = manifest(&f.binary());
        m["allowed_origins"] =
            serde_json::json!(["chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/"]);
        f.manifest(m);
        assert_eq!(f.find(), Err(HostError::NotAllowed));
    }

    #[test]
    fn refuses_binary_outside_allowed_dirs() {
        let f = Fixture::new();
        let outside = f.root().join("elsewhere");
        std::fs::write(&outside, "x").unwrap();
        std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o755)).unwrap();
        f.manifest(manifest(&outside));
        assert!(matches!(f.find(), Err(HostError::BadBinary(_))));
        // A symlink inside the allowed folder that points out is judged by its target.
        let link = f.root().join("apps/link");
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        f.manifest(manifest(&link));
        assert!(matches!(f.find(), Err(HostError::BadBinary(_))));
    }

    #[test]
    fn refuses_non_stdio_and_wrong_name() {
        let f = Fixture::new();
        let mut m = manifest(&f.binary());
        m["type"] = "socket".into();
        f.manifest(m);
        assert_eq!(f.find(), Err(HostError::NotFound));
        let mut m = manifest(&f.binary());
        m["name"] = "com.1password.1password".into();
        f.manifest(m);
        assert_eq!(f.find(), Err(HostError::NotFound));
    }

    #[test]
    fn team_check_rejects_apple_binary_for_bitwarden_team() {
        assert!(!signed_by_team(Path::new("/bin/ls"), "LTZ2PFU5D6"));
        assert!(!signed_by_team(Path::new("/bin/ls"), "X\" or anchor apple"));
    }

    #[test]
    fn apple_requirement_accepts_bin_ls() {
        assert!(satisfies(Path::new("/bin/ls"), "anchor apple"));
        let f = Fixture::new();
        assert!(
            !satisfies(&f.binary(), "anchor apple"),
            "unsigned script must fail"
        );
    }

    #[test]
    fn frame_round_trip() {
        let mut bytes = frame(br#"{"a":1}"#);
        bytes.extend(frame(b"2"));
        let mut r = bytes.as_slice();
        assert_eq!(read_frame(&mut r).unwrap().unwrap(), br#"{"a":1}"#);
        assert_eq!(read_frame(&mut r).unwrap().unwrap(), b"2");
        assert_eq!(read_frame(&mut r).unwrap(), None);
    }

    #[test]
    fn oversized_frame_is_error() {
        let bytes = ((MAX_MESSAGE + 1) as u32).to_ne_bytes();
        assert!(read_frame(&mut bytes.as_slice()).is_err());
    }
}
