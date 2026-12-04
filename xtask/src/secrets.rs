//! Scans tracked files for private signing material before anything is published.

use anyhow::{Result, bail};
use std::path::PathBuf;

#[derive(Debug, PartialEq, Eq)]
pub struct Finding {
    pub path: PathBuf,
    pub line: usize,
    pub kind: &'static str,
}

const BAD_EXT: [&str; 6] = ["p12", "pfx", "pem", "key", "keychain", "keychain-db"];

fn is_b64(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/' || b == b'=')
}

/// True when `rest` (after a marker word) starts, past separators, with a long base64 run.
fn b64_run_follows(rest: &str) -> bool {
    let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || ":=\"'-<>/".contains(c));
    let run = rest
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'+' || *b == b'/' || *b == b'=')
        .count();
    run >= 43
}

pub fn scan(files: &[(PathBuf, Vec<u8>)]) -> Vec<Finding> {
    let mut out = Vec::new();
    for (path, bytes) in files {
        // The committed public key is meant to be public.
        if path
            .file_name()
            .is_some_and(|n| n == "sparkle-public-key.txt")
        {
            continue;
        }
        let mut push = |line, kind| {
            out.push(Finding {
                path: path.clone(),
                line,
                kind,
            });
        };
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if BAD_EXT.contains(&ext) {
            push(0, "key or certificate file");
        }
        let lossy = String::from_utf8_lossy(bytes);
        let lower_path = path.to_string_lossy().to_lowercase();
        let suspicious_path = lower_path.contains("private") || lower_path.contains("ed25519");
        for (n, line) in lossy.lines().enumerate() {
            let n = n + 1;
            let t = line.trim();
            if t.starts_with("-----BEGIN ") && t.contains("PRIVATE KEY-----") {
                push(n, "PEM private key");
            }
            if suspicious_path && (43..=88).contains(&t.len()) && is_b64(t) {
                push(n, "base64 line in a private-named file");
            }
            for marker in ["SUPrivateEDKey", "PRIVATE KEY"] {
                if let Some(i) = line.find(marker)
                    && b64_run_follows(&line[i + marker.len()..])
                {
                    push(n, "private key marker followed by base64");
                }
            }
        }
    }
    out
}

/// `cargo xtask secrets`: scans `git ls-files`; fails on any finding.
pub fn run() -> Result<()> {
    let root = crate::bundle::root();
    let list = crate::sign::tool(
        std::process::Command::new("git")
            .current_dir(&root)
            .args(["ls-files", "-z"]),
    )?;
    let files: Vec<(PathBuf, Vec<u8>)> = list
        .split('\0')
        .filter(|p| !p.is_empty())
        .filter_map(|p| Some((PathBuf::from(p), std::fs::read(root.join(p)).ok()?)))
        .collect();
    let findings = scan(&files);
    for f in &findings {
        eprintln!("{}:{}: {}", f.path.display(), f.line, f.kind);
    }
    if !findings.is_empty() {
        bail!(
            "{} private-material finding(s); nothing was published",
            findings.len()
        );
    }
    println!("secrets: {} tracked files clean", files.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(path: &str, text: &str) -> Vec<(PathBuf, Vec<u8>)> {
        vec![(PathBuf::from(path), text.as_bytes().to_vec())]
    }

    const B64: &str = "Zm9vYmFyYmF6cXV4Zm9vYmFyYmF6cXV4Zm9vYmFyYmE=";

    #[test]
    fn pem_private_key_is_flagged() {
        let text = format!(
            "{} PRIVATE KEY-----\nabc\n",
            ["-----", "BEGIN RSA"].concat()
        );
        assert_eq!(scan(&f("a.txt", &text))[0].kind, "PEM private key");
    }

    #[test]
    fn p12_file_is_flagged() {
        assert_eq!(
            scan(&f("certs/id.p12", "x"))[0].kind,
            "key or certificate file"
        );
    }

    #[test]
    fn public_key_file_is_allowed() {
        let p = "crates/onyx-app-mac/resources/sparkle-public-key.txt";
        assert!(scan(&f(p, B64)).is_empty());
    }

    #[test]
    fn private_named_file_with_base64_is_flagged() {
        assert_eq!(scan(&f("notes/private-key.txt", B64)).len(), 1);
        let marker = format!("{}: {B64}", ["SUPrivate", "EDKey"].concat());
        assert_eq!(scan(&f("a.md", &marker)).len(), 1);
    }

    #[test]
    fn normal_source_files_pass() {
        assert!(
            scan(&f(
                "src/lib.rs",
                "fn main() { let x = \"PRIVATE KEY\"; }\n// SUPrivateEDKey is never read\n"
            ))
            .is_empty()
        );
    }

    #[test]
    fn repo_head_is_clean() {
        let root = crate::bundle::root();
        let list = crate::sign::tool(
            std::process::Command::new("git")
                .current_dir(&root)
                .args(["ls-files", "-z"]),
        )
        .unwrap();
        let files: Vec<(PathBuf, Vec<u8>)> = list
            .split('\0')
            .filter(|p| !p.is_empty())
            .filter_map(|p| Some((PathBuf::from(p), std::fs::read(root.join(p)).ok()?)))
            .collect();
        assert_eq!(scan(&files), vec![]);
    }
}
