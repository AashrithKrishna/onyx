//! Downloads model, history file, picture-in-picture policy and media-controls rules. Pure Rust.
pub mod external;
pub mod fast;
pub mod list;
pub mod media;
pub mod pip;
pub mod store;
pub mod tidy;

/// A file name safe to show and to create: one path component, no controls or bidi marks, no
/// leading dots. Idempotent. (The same rules as `onyx-security`'s, kept here so this crate
/// stays free of it.)
pub fn sanitize_name(name: &str) -> String {
    const BIDI: [char; 9] = [
        '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}', '\u{202E}', '\u{2066}', '\u{2067}',
        '\u{2068}', '\u{2069}',
    ];
    let cleaned: String = name
        .chars()
        .filter(|c| !c.is_control() && !BIDI.contains(c))
        .map(|c| if c == '/' || c == '\\' { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim_start_matches('.');
    if cleaned.is_empty() {
        return "download".into();
    }
    let mut out = String::new();
    for c in cleaned.chars() {
        if out.len() + c.len_utf8() > 255 {
            break;
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_paths_controls_and_rtl() {
        assert_eq!(sanitize_name("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(sanitize_name("a\u{202E}gpj.exe"), "agpj.exe");
        assert_eq!(sanitize_name(""), "download");
        assert_eq!(sanitize_name("...."), "download");
        assert_eq!(sanitize_name(&"x".repeat(400)).len(), 255);
        let once = sanitize_name("a/b");
        assert_eq!(sanitize_name(&once), once);
    }
}
