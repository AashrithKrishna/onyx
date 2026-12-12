//! Which browsers are on this Mac, and which one is the default.

use crate::model::*;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub struct Detected {
    pub kind: BrowserKind,
    pub app: Option<PathBuf>,
    pub has_data: bool,
    pub is_default: bool,
}

/// The default browser. The Mac implementation (`LSCopyDefaultApplicationURLForURL`) lives in the app.
pub trait DefaultBrowser {
    fn default_browser(&self) -> Option<BrowserKind>;
}

pub struct NoDefault;
impl DefaultBrowser for NoDefault {
    fn default_browser(&self) -> Option<BrowserKind> {
        None
    }
}

/// Reads the https handler from the LaunchServices preferences file.
pub struct LaunchServicesPlist {
    pub home: PathBuf,
}

impl DefaultBrowser for LaunchServicesPlist {
    fn default_browser(&self) -> Option<BrowserKind> {
        default_from_launch_services(&self.home)
            .as_deref()
            .and_then(kind_from_bundle_id)
    }
}

/// The bundle id handling `https` in `LSHandlers`, or `http` when there is no https entry.
pub fn default_from_launch_services(home: &std::path::Path) -> Option<String> {
    let path = home
        .join("Library/Preferences/com.apple.LaunchServices/com.apple.launchservices.secure.plist");
    let v: plist::Value = plist::from_file(path).ok()?;
    let handlers = v.as_dictionary()?.get("LSHandlers")?.as_array()?;
    let find = |scheme: &str| {
        handlers
            .iter()
            .filter_map(|h| h.as_dictionary())
            .find_map(|h| {
                (h.get("LSHandlerURLScheme")?
                    .as_string()?
                    .eq_ignore_ascii_case(scheme))
                .then(|| h.get("LSHandlerRoleAll")?.as_string().map(str::to_owned))?
            })
    };
    find("https").or_else(|| find("http"))
}

pub fn kind_from_bundle_id(id: &str) -> Option<BrowserKind> {
    let id = id.to_ascii_lowercase();
    Some(match id.as_str() {
        "com.apple.safari" => BrowserKind::Safari,
        "com.google.chrome" => BrowserKind::Chrome,
        "com.brave.browser" => BrowserKind::Brave,
        "com.microsoft.edgemac" => BrowserKind::Edge,
        "com.vivaldi.vivaldi" => BrowserKind::Vivaldi,
        "com.operasoftware.opera" => BrowserKind::Opera,
        "company.thebrowser.browser" => BrowserKind::Arc,
        "company.thebrowser.dia" => BrowserKind::Dia,
        "com.kagi.kagimacos" => BrowserKind::Orion,
        "org.mozilla.firefox" => BrowserKind::Firefox,
        "app.zen-browser.zen" => BrowserKind::Zen,
        _ if id.contains("ardia") => BrowserKind::Ardia,
        _ => return None,
    })
}

/// Installed browsers, the default first, the rest in `BrowserKind::ALL` order.
pub fn detect(env: &Env, default: &dyn DefaultBrowser) -> Vec<Detected> {
    let def = default.default_browser();
    let mut out: Vec<Detected> = BrowserKind::ALL
        .iter()
        .filter_map(|&kind| {
            let app = kind
                .app_names()
                .iter()
                .find_map(|n| env.app_dirs.iter().map(|d| d.join(n)).find(|p| p.exists()));
            let has_data = if kind == BrowserKind::Safari {
                env.safari_dirs()
                    .iter()
                    .any(|d| d.join("History.db").exists() || d.join("Bookmarks.plist").exists())
            } else {
                !env.data_dirs(kind).is_empty()
            };
            (app.is_some() || has_data).then_some(Detected {
                kind,
                app,
                has_data,
                is_default: def == Some(kind),
            })
        })
        .collect();
    out.sort_by_key(|d| !d.is_default);
    out
}
