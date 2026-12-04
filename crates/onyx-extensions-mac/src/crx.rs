//! Chrome Web Store IDs, the update-service URL and CRX header stripping. Pure.

use crate::ExtensionError;

/// Reported to the update service when the current Chrome version can't be looked up.
pub const FALLBACK_CHROME_VERSION: &str = "141.0.7390.78";

/// Store IDs are 32 characters in `a`..=`p`.
pub fn is_valid_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

/// The URL that redirects to the current CRX for `id`. Every interpolated value is checked to
/// be `a`-`p`, digits or dots, so nothing needs escaping.
pub fn update_url(id: &str, prod_version: &str) -> Option<String> {
    let version_ok = !prod_version.is_empty()
        && prod_version
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b'.');
    (is_valid_id(id) && version_ok).then(|| {
        format!(
            "https://clients2.google.com/service/update2/crx?response=redirect&prodversion={prod_version}\
             &acceptformat=crx3&x=id%3D{id}%26installsource%3Dondemand%26uc"
        )
    })
}

/// The zip inside a CRX (version 2 or 3).
// shortcut: the CRX signature is not verified; trust rests on HTTPS to Google's update host.
// Verify the RSA proof against the ID if sideloaded CRX files are ever accepted.
pub fn crx_to_zip(crx: &[u8]) -> Result<&[u8], ExtensionError> {
    let u32_at = |at: usize| -> Result<usize, ExtensionError> {
        crx.get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
            .ok_or(ExtensionError::BadCrx("truncated header"))
    };
    if crx.get(..4) != Some(b"Cr24") {
        return Err(ExtensionError::BadCrx("not a CRX file"));
    }
    let start = match u32_at(4)? {
        2 => u32_at(8)?
            .checked_add(u32_at(12)?)
            .and_then(|n| n.checked_add(16)),
        3 => u32_at(8)?.checked_add(12),
        _ => return Err(ExtensionError::BadCrx("unknown CRX version")),
    }
    .ok_or(ExtensionError::BadCrx("header too long"))?;
    match crx.get(start..) {
        Some(zip) if !zip.is_empty() => Ok(zip),
        _ => Err(ExtensionError::BadCrx("header longer than file")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZIP: &[u8] = b"PK\x03\x04fake zip body";

    fn le(n: u32) -> [u8; 4] {
        n.to_le_bytes()
    }

    fn crx3(header: &[u8], body: &[u8]) -> Vec<u8> {
        [
            b"Cr24".as_slice(),
            &le(3),
            &le(header.len() as u32),
            header,
            body,
        ]
        .concat()
    }

    #[test]
    fn crx3_strips_header() {
        let crx = crx3(&[7; 300], ZIP);
        assert_eq!(crx_to_zip(&crx).unwrap(), ZIP);
    }

    #[test]
    fn crx2_strips_key_and_signature() {
        let crx = [
            b"Cr24".as_slice(),
            &le(2),
            &le(5),
            &le(3),
            &[1; 5],
            &[2; 3],
            ZIP,
        ]
        .concat();
        assert_eq!(crx_to_zip(&crx).unwrap(), ZIP);
    }

    #[test]
    fn rejects_bad_magic() {
        let mut crx = crx3(&[0; 4], ZIP);
        crx[0] = b'X';
        assert!(crx_to_zip(&crx).is_err());
        assert!(crx_to_zip(ZIP).is_err());
        assert!(crx_to_zip(b"").is_err());
    }

    #[test]
    fn rejects_header_longer_than_file() {
        let mut crx = crx3(&[0; 4], ZIP);
        crx[8..12].copy_from_slice(&le(u32::MAX));
        assert!(crx_to_zip(&crx).is_err());
        let truncated = [b"Cr24".as_slice(), &le(3), &le(10)].concat();
        assert!(crx_to_zip(&truncated).is_err());
        let crx2_overflow = [b"Cr24".as_slice(), &le(2), &le(u32::MAX), &le(u32::MAX)].concat();
        assert!(crx_to_zip(&crx2_overflow).is_err());
    }

    #[test]
    fn rejects_version_4() {
        let mut crx = crx3(&[0; 4], ZIP);
        crx[4] = 4;
        assert!(crx_to_zip(&crx).is_err());
    }

    #[test]
    fn ids_are_32_a_to_p() {
        assert!(is_valid_id("nngceckbapebfimnlniiiahkandclblb"));
        assert!(!is_valid_id("NNGCECKBAPEBFIMNLNIIIAHKANDCLBLB"));
        assert!(!is_valid_id("qngceckbapebfimnlniiiahkandclblb"));
        assert!(!is_valid_id("ngceckbapebfimnlniiiahkandclblb"));
        assert!(!is_valid_id("../ceckbapebfimnlniiiahkandclblb"));
    }

    #[test]
    fn update_url_matches_spec_and_rejects_bad_input() {
        assert_eq!(
            update_url("nngceckbapebfimnlniiiahkandclblb", "141.0.7390.78").unwrap(),
            "https://clients2.google.com/service/update2/crx?response=redirect&prodversion=141.0.7390.78\
             &acceptformat=crx3&x=id%3Dnngceckbapebfimnlniiiahkandclblb%26installsource%3Dondemand%26uc"
        );
        assert!(update_url("nngceckbapebfimnlniiiahkandclblb", "141&x=1").is_none());
        assert!(update_url("nngceckbapebfimnlniiiahkandclblb", "").is_none());
        assert!(update_url("bad", "141").is_none());
    }
}
