//! "Bring your extensions": the extensions the other browsers had, as Chrome Web Store ones
//! Onyx can install. Chromium-family browsers keep Web Store ids already; a Firefox or Zen
//! add-on counts only when it is one we know a Web Store twin of. Everything else is left out
//! (there is nothing to install), so the step is skipped when this list is empty.

use onyx_importers::BrowserKind;

use crate::msg::ExtensionCard;
use crate::service::Prepared;
use crate::sources::Source;

/// (Firefox add-on id, Chrome Web Store id, name) for popular extensions on both stores.
const KNOWN: &[(&str, &str, &str)] = &[
    (
        "uBlock0@raymondhill.net",
        "cjpalhdlnbpafiamejdnhcphjbkeiagm",
        "uBlock Origin",
    ),
    (
        "{446900e4-71c2-419f-a6a7-df9c091e268b}",
        "nngceckbapebfimnlniiiahkandclblb",
        "Bitwarden",
    ),
    (
        "addon@darkreader.org",
        "eimadpbcbfnmbkopoojfekhnkhdbieeh",
        "Dark Reader",
    ),
    (
        "{d634138d-c276-4fc8-924b-40a0ea21d284}",
        "aeblfdkhhhdcdjpifhhbdiojplfjncoa",
        "1Password",
    ),
    (
        "sponsorBlocker@ajay.app",
        "mnjggcdmjocbbbhaepdhchncahnbgone",
        "SponsorBlock",
    ),
    (
        "jid1-MnnxcxisBPnSXQ@jetpack",
        "pkehgijcmpdhfbdbbnkijodmdjhbjlgp",
        "Privacy Badger",
    ),
];

/// A Chrome Web Store id: 32 letters from a to p.
pub fn is_store_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

fn name_of(chrome_id: &str) -> String {
    KNOWN.iter().find(|(_, c, _)| *c == chrome_id).map_or_else(
        || format!("Extension {}…", &chrome_id[..8]),
        |(_, _, n)| (*n).to_owned(),
    )
}

/// The installable extensions the read sources had, each once, in the order found.
pub fn suggest(prepared: &[Prepared]) -> Vec<ExtensionCard> {
    let mut out: Vec<ExtensionCard> = Vec::new();
    for p in prepared {
        let (Source::Browser(kind), Some(bundle)) = (p.source, &p.bundle) else {
            continue;
        };
        for id in bundle.profiles.iter().flat_map(|pr| &pr.extension_ids) {
            let chrome = if is_store_id(id) {
                Some(id.as_str())
            } else {
                KNOWN.iter().find(|(f, _, _)| f == id).map(|(_, c, _)| *c)
            };
            if let Some(chrome) = chrome
                && !out.iter().any(|c| c.id == chrome)
            {
                out.push(ExtensionCard {
                    id: chrome.to_owned(),
                    name: name_of(chrome),
                    from: kind_name(kind),
                });
            }
        }
    }
    out
}

fn kind_name(kind: BrowserKind) -> String {
    kind.name().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::{CountRow, RowState};
    use onyx_importers::{ImportBundle, ImportedProfile};

    fn prepared(kind: BrowserKind, ids: &[&str]) -> Prepared {
        Prepared {
            source: Source::Browser(kind),
            bundle: Some(ImportBundle {
                profiles: vec![ImportedProfile {
                    extension_ids: ids.iter().map(|s| (*s).to_owned()).collect(),
                    ..Default::default()
                }],
                ..ImportBundle::new(kind)
            }),
            nook: None,
            row: CountRow::empty(Source::Browser(kind), RowState::Ready),
        }
    }

    #[test]
    fn chromium_ids_pass_and_firefox_ids_map_when_known() {
        let got = suggest(&[
            prepared(
                BrowserKind::Chrome,
                &[
                    "cjpalhdlnbpafiamejdnhcphjbkeiagm",
                    "abcdefghijklmnopabcdefghijklmnop",
                ],
            ),
            prepared(
                BrowserKind::Firefox,
                &[
                    "uBlock0@raymondhill.net",
                    "addon@darkreader.org",
                    "unknown@nobody",
                ],
            ),
        ]);
        let ids: Vec<&str> = got.iter().map(|c| c.id.as_str()).collect();
        // uBlock appears once (Chrome had it first); the unknown add-on has no Web Store twin.
        assert_eq!(
            ids,
            [
                "cjpalhdlnbpafiamejdnhcphjbkeiagm",
                "abcdefghijklmnopabcdefghijklmnop",
                "eimadpbcbfnmbkopoojfekhnkhdbieeh"
            ]
        );
        assert_eq!(got[0].name, "uBlock Origin");
        assert_eq!(got[0].from, "Chrome");
        assert!(got[1].name.starts_with("Extension abcdefgh"));
        assert_eq!(got[2].from, "Firefox");
    }

    #[test]
    fn nothing_found_is_empty_and_bad_ids_never_pass() {
        assert!(suggest(&[]).is_empty());
        assert!(
            suggest(&[prepared(
                BrowserKind::Chrome,
                &["short", "ABCDEFGHIJKLMNOPABCDEFGHIJKLMNOP"]
            )])
            .is_empty()
        );
        assert!(
            is_store_id("nngceckbapebfimnlniiiahkandclblb")
                && !is_store_id("nngceckbapebfimnlniiiahkandclblz")
        );
    }
}
