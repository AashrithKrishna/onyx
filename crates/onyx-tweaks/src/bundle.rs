//! Boost export/import: a versioned JSON file (`save/load as a file`).
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::boost::{
    Boost, MAX_BOOSTS, MAX_CSS_BYTES, MAX_SCRIPT_BYTES, is_allowed_zap, remove_bait_rules,
    strip_remote_css,
};

pub const FORMAT: &str = "onyx-boosts";
pub const VERSION: u32 = 1;
pub const MAX_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum BundleError {
    #[error("The file is larger than 2 MB.")]
    TooLarge,
    #[error("This is not an Onyx Boost file.")]
    NotABoostFile,
    #[error("This file was made by a newer version of Onyx.")]
    Newer,
    #[error("Too many Boosts in one file.")]
    TooMany,
    #[error("A Boost has an invalid site.")]
    InvalidHost,
    #[error("A Boost's code is too large.")]
    CodeTooLarge,
}

#[derive(Serialize, Deserialize)]
struct File {
    format: String,
    version: u32,
    boosts: Vec<Boost>,
}

pub fn export(boosts: &[Boost]) -> String {
    let file = File {
        format: FORMAT.into(),
        version: VERSION,
        boosts: boosts.to_vec(),
    };
    // Value -> string sorts the keys, so the same Boosts give the same file.
    let value = serde_json::to_value(file).expect("Boost is plain data");
    serde_json::to_string_pretty(&value).expect("a Value always serialises")
}

/// Validated and ready to preview: scripts arrive disabled, ids are new, remote CSS and bad
/// selectors are gone, and a bad host refuses the whole file.
pub fn import(bytes: &[u8]) -> Result<Vec<Boost>, BundleError> {
    if bytes.len() > MAX_BYTES {
        return Err(BundleError::TooLarge);
    }
    let file: File = serde_json::from_slice(bytes).map_err(|_| BundleError::NotABoostFile)?;
    if file.format != FORMAT {
        return Err(BundleError::NotABoostFile);
    }
    if file.version > VERSION {
        return Err(BundleError::Newer);
    }
    if file.boosts.len() > MAX_BOOSTS {
        return Err(BundleError::TooMany);
    }
    file.boosts
        .into_iter()
        .map(|mut b| {
            b.host = Boost::normalize_host(&b.host);
            if b.host.is_empty() {
                return Err(BundleError::InvalidHost);
            }
            if b.css.len() > MAX_CSS_BYTES || b.script.len() > MAX_SCRIPT_BYTES {
                return Err(BundleError::CodeTooLarge);
            }
            b.id = Uuid::new_v4();
            b.script_enabled = false;
            b.css = remove_bait_rules(&strip_remote_css(&b.css));
            b.zaps.retain(|z| is_allowed_zap(z));
            b.focus.retain(|z| is_allowed_zap(z));
            Ok(b)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boost::TextCase;

    fn sample() -> Boost {
        let mut b = Boost::new("example.com");
        b.name = "Calm".into();
        b.brightness = 0.8;
        b.saturation = 0.6;
        b.size = 1.2;
        b.dark_page = true;
        b.text_case = TextCase::Lowercase;
        b.zaps = vec![".ad".into()];
        b.focus = vec!["main".into()];
        b.disable_on_anonymous = true;
        b.css = "p{margin:0}".into();
        b
    }

    fn file_with(boost: serde_json::Value) -> Vec<u8> {
        serde_json::json!({"format": FORMAT, "version": 1, "boosts": [boost]})
            .to_string()
            .into_bytes()
    }

    #[test]
    fn export_import_round_trip_keeps_visuals_zaps_focus() {
        let b = sample();
        let got = import(export(std::slice::from_ref(&b)).as_bytes()).unwrap();
        assert_eq!(got.len(), 1);
        let g = &got[0];
        assert_ne!(g.id, b.id);
        assert_eq!(
            Boost {
                id: b.id,
                ..g.clone()
            },
            b
        );
    }

    #[test]
    fn export_is_deterministic() {
        let b = sample();
        assert_eq!(export(std::slice::from_ref(&b)), export(&[b]));
    }

    #[test]
    fn import_forces_scripts_off_and_new_ids() {
        let mut b = sample();
        b.script = "alert(1)".into();
        b.script_enabled = true;
        let got = import(export(std::slice::from_ref(&b)).as_bytes()).unwrap();
        assert!(!got[0].script_enabled);
        assert_eq!(got[0].script, "alert(1)");
        assert_ne!(got[0].id, b.id);
    }

    #[test]
    fn import_strips_url_and_import_from_css() {
        let mut b = sample();
        b.css =
            "@import url(//e.com/x.css); a{background:url(https://e.com/p.png)} b{top:0}".into();
        let css = &import(export(&[b]).as_bytes()).unwrap()[0].css;
        assert!(!css.contains("e.com") && !css.contains("import"), "{css}");
        assert!(css.contains("b{top:0}"));
    }

    #[test]
    fn import_filters_bad_zaps() {
        let mut b = sample();
        b.zaps = vec![".ok".into(), "a{}".into(), "#player-ads".into()];
        b.focus = vec!["x##y".into(), "main".into()];
        let g = &import(export(&[b]).as_bytes()).unwrap()[0];
        assert_eq!(
            (g.zaps.clone(), g.focus.clone()),
            (vec![".ok".to_string()], vec!["main".to_string()])
        );
    }

    #[test]
    fn import_rejects_bad_host() {
        assert_eq!(
            import(&file_with(serde_json::json!({"host":"com"}))),
            Err(BundleError::InvalidHost)
        );
    }

    #[test]
    fn import_rejects_newer_version_wrong_format_and_garbage() {
        let newer = serde_json::json!({"format": FORMAT, "version": 2, "boosts": []}).to_string();
        assert_eq!(import(newer.as_bytes()), Err(BundleError::Newer));
        let other = serde_json::json!({"format": "x", "version": 1, "boosts": []}).to_string();
        assert_eq!(import(other.as_bytes()), Err(BundleError::NotABoostFile));
        assert_eq!(import(b"[]"), Err(BundleError::NotABoostFile));
    }

    #[test]
    fn import_rejects_over_2mib_and_over_200_boosts_and_big_code() {
        assert_eq!(
            import(&vec![b' '; MAX_BYTES + 1]),
            Err(BundleError::TooLarge)
        );
        let many = serde_json::json!({"format": FORMAT, "version": 1,
            "boosts": (0..=MAX_BOOSTS).map(|_| serde_json::json!({"host":"a.com"})).collect::<Vec<_>>()});
        assert_eq!(
            import(many.to_string().as_bytes()),
            Err(BundleError::TooMany)
        );
        let big = file_with(
            serde_json::json!({"host":"a.com","script":"a".repeat(MAX_SCRIPT_BYTES + 1)}),
        );
        assert_eq!(import(&big), Err(BundleError::CodeTooLarge));
    }
}
