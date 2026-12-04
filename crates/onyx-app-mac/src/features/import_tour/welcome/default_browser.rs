//! "Make Onyx my default browser": asks macOS, which shows its own confirmation. Only possible
//! once `Info.plist` declares the `http` and `https` schemes (step 12 adds them).

use std::path::PathBuf;

use block2::RcBlock;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{NSError, NSString, NSURL};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefaultBrowserReply {
    Asked,
    NotEligible,
}

impl DefaultBrowserReply {
    pub fn id(self) -> &'static str {
        match self {
            Self::Asked => "asked",
            Self::NotEligible => "notEligible",
        }
    }
}

/// True when an `Info.plist` lists both web schemes among its URL schemes.
pub fn eligible(info_plist: &str) -> bool {
    let Some(types) = info_plist.split("<key>CFBundleURLTypes</key>").nth(1) else {
        return false;
    };
    ["http", "https"]
        .iter()
        .all(|s| types.contains(&format!("<string>{s}</string>")))
}

/// `Onyx.app`, when this binary runs from a bundle.
fn bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let app = exe.parent()?.parent()?.parent()?.to_path_buf();
    (app.extension()? == "app").then_some(app)
}

pub fn request() -> DefaultBrowserReply {
    let Some(app) = bundle() else {
        return DefaultBrowserReply::NotEligible;
    };
    let plist = std::fs::read_to_string(app.join("Contents/Info.plist")).unwrap_or_default();
    if !eligible(&plist) {
        return DefaultBrowserReply::NotEligible;
    }
    let url = NSURL::fileURLWithPath(&NSString::from_str(&app.to_string_lossy()));
    let done = RcBlock::new(|error: *mut NSError| {
        if !error.is_null() {
            eprintln!("onyx: macOS didn't make Onyx the default browser");
        }
    });
    for scheme in ["http", "https"] {
        NSWorkspace::sharedWorkspace().setDefaultApplicationAtURL_toOpenURLsWithScheme_completionHandler(
            &url,
            &NSString::from_str(scheme),
            Some(&done),
        );
    }
    DefaultBrowserReply::Asked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_browser_eligible_only_with_http_scheme() {
        let ours = include_str!("../../../../resources/Info.plist");
        // Step 12 declared `http` and `https` in the bundle's URL types.
        assert!(eligible(ours));
        let web = "<key>CFBundleURLTypes</key><array><dict><key>CFBundleURLSchemes</key>\
                   <array><string>http</string><string>https</string></array></dict></array>";
        assert!(eligible(web));
        assert!(!eligible("<string>http</string><string>https</string>"));
    }
}
