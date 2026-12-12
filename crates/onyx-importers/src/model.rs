//! What the readers produce. Nothing here touches the disk.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum BrowserKind {
    Safari,
    Chrome,
    Brave,
    Edge,
    Vivaldi,
    Opera,
    Arc,
    Dia,
    Ardia,
    Orion,
    Firefox,
    Zen,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Chromium,
    Gecko,
    WebKit,
}

impl BrowserKind {
    pub const ALL: [BrowserKind; 12] = [
        Self::Safari,
        Self::Chrome,
        Self::Brave,
        Self::Edge,
        Self::Vivaldi,
        Self::Opera,
        Self::Arc,
        Self::Dia,
        Self::Ardia,
        Self::Orion,
        Self::Firefox,
        Self::Zen,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Safari => "Safari",
            Self::Chrome => "Chrome",
            Self::Brave => "Brave",
            Self::Edge => "Edge",
            Self::Vivaldi => "Vivaldi",
            Self::Opera => "Opera",
            Self::Arc => "Arc",
            Self::Dia => "Dia",
            Self::Ardia => "Ardia",
            Self::Orion => "Orion",
            Self::Firefox => "Firefox",
            Self::Zen => "Zen",
        }
    }

    pub fn family(self) -> Family {
        match self {
            Self::Safari | Self::Orion => Family::WebKit,
            Self::Firefox | Self::Zen => Family::Gecko,
            _ => Family::Chromium,
        }
    }

    /// App bundle names looked for in the applications folders.
    pub fn app_names(self) -> &'static [&'static str] {
        match self {
            Self::Safari => &["Safari.app"],
            Self::Chrome => &["Google Chrome.app"],
            Self::Brave => &["Brave Browser.app"],
            Self::Edge => &["Microsoft Edge.app"],
            Self::Vivaldi => &["Vivaldi.app"],
            Self::Opera => &["Opera.app", "Opera GX.app"],
            Self::Arc => &["Arc.app"],
            Self::Dia => &["Dia.app"],
            Self::Ardia => &["Ardia.app"],
            Self::Orion => &["Orion.app", "Orion RC.app"],
            Self::Firefox => &["Firefox.app"],
            Self::Zen => &["Zen.app", "Zen Browser.app"],
        }
    }

    /// Data folders under `~/Library/Application Support` (Safari's is under `~/Library`).
    pub fn support_dirs(self) -> &'static [&'static str] {
        match self {
            Self::Safari => &[],
            Self::Chrome => &["Google/Chrome"],
            Self::Brave => &["BraveSoftware/Brave-Browser"],
            Self::Edge => &["Microsoft Edge"],
            Self::Vivaldi => &["Vivaldi"],
            Self::Opera => &["com.operasoftware.Opera", "com.operasoftware.OperaGX"],
            Self::Arc => &["Arc"],
            Self::Dia => &["Dia"],
            Self::Ardia => &["Ardia"],
            Self::Orion => &["Orion"],
            Self::Firefox => &["Firefox"],
            Self::Zen => &["zen", "Zen"],
        }
    }
}

/// Where to look. Tests point `home` at a synthetic directory.
#[derive(Clone, Debug)]
pub struct Env {
    pub home: PathBuf,
    pub app_dirs: Vec<PathBuf>,
}

impl Env {
    pub fn new(home: impl Into<PathBuf>, app_dirs: Vec<PathBuf>) -> Env {
        Env {
            home: home.into(),
            app_dirs,
        }
    }

    pub fn system() -> Env {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        Env {
            app_dirs: vec![PathBuf::from("/Applications"), home.join("Applications")],
            home,
        }
    }

    pub fn app_support(&self) -> PathBuf {
        self.home.join("Library/Application Support")
    }

    pub fn safari_dir(&self) -> PathBuf {
        self.home.join("Library/Safari")
    }

    /// Where Safari's files can be: its usual folder, then the same folder inside Safari's container.
    pub fn safari_dirs(&self) -> [PathBuf; 2] {
        [
            self.safari_dir(),
            self.home
                .join("Library/Containers/com.apple.Safari/Data/Library/Safari"),
        ]
    }

    /// The existing data folders of a browser.
    pub fn data_dirs(&self, kind: BrowserKind) -> Vec<PathBuf> {
        let base = self.app_support();
        let mut out: Vec<PathBuf> = Vec::new();
        for d in kind.support_dirs() {
            let p = base.join(d);
            // A case-insensitive volume answers for both spellings; list each folder once.
            let same = |q: &PathBuf| {
                q.canonicalize()
                    .ok()
                    .zip(p.canonicalize().ok())
                    .is_some_and(|(a, b)| a == b)
            };
            if p.is_dir() && !out.iter().any(same) {
                out.push(p);
            }
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Tab {
        url: String,
        title: String,
        custom_title: Option<String>,
    },
    Folder {
        title: String,
        children: Vec<Node>,
    },
}

impl Node {
    pub fn tab(url: &str, title: &str) -> Node {
        Node::Tab {
            url: url.to_owned(),
            title: title.to_owned(),
            custom_title: None,
        }
    }

    pub fn folder(title: &str, children: Vec<Node>) -> Node {
        Node::Folder {
            title: title.to_owned(),
            children,
        }
    }
}

/// `(tabs, folders)` in a forest.
pub fn count_nodes(nodes: &[Node]) -> (usize, usize) {
    nodes.iter().fold((0, 0), |(t, f), n| match n {
        Node::Tab { .. } => (t + 1, f),
        Node::Folder { children, .. } => {
            let (ct, cf) = count_nodes(children);
            (t + ct, f + cf + 1)
        }
    })
}

/// Only web pages are imported.
pub fn is_web_url(url: &str) -> bool {
    let u = url.trim_start().to_ascii_lowercase();
    u.starts_with("http://") || u.starts_with("https://")
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImportedSpace {
    pub name: String,
    /// An emoji or symbol name when the browser has one.
    pub icon: Option<String>,
    /// `#RRGGBB`.
    pub colour: Option<String>,
    /// The browser's own theme data (Zen gradient), passed through for step 5a.
    pub theme: Option<serde_json::Value>,
    pub favourites: Vec<Node>,
    pub pinned: Vec<Node>,
    pub tabs: Vec<Node>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    pub visit_count: u32,
    /// Unix seconds.
    pub last_visit: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SearchEngine {
    pub name: String,
    pub url_template: Option<String>,
}

/// An Arc Air Traffic Control rule Onyx can express.
#[derive(Clone, Debug, PartialEq)]
pub struct RoutingRule {
    pub domain: String,
    pub path_prefix: Option<String>,
    /// Name of the imported space it sends links to.
    pub space: String,
}

#[derive(Clone, Debug, Default)]
pub struct ImportedProfile {
    /// The browser's own key for the profile (a folder name like "Profile 1"); empty when it has one profile.
    pub id: String,
    pub name: String,
    pub spaces: Vec<ImportedSpace>,
    /// Bookmarks become folders.
    pub bookmarks: Vec<Node>,
    pub history: Vec<HistoryEntry>,
    pub search_engine: Option<SearchEngine>,
    pub extension_ids: Vec<String>,
    pub routing_rules: Vec<RoutingRule>,
    /// What could not be read in this profile and why, in plain words (no paths).
    pub notes: Vec<String>,
}

/// A profile a person can choose to import, named as the browser names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProfileInfo {
    pub id: String,
    pub name: String,
    pub last_used: bool,
}

#[derive(Clone, Debug)]
pub struct ImportBundle {
    pub source: BrowserKind,
    pub profiles: Vec<ImportedProfile>,
    /// Arc rules of a shape Onyx cannot hold.
    pub skipped_routing_rules: usize,
    /// Problems that are not about one profile.
    pub notes: Vec<String>,
}

impl ImportBundle {
    pub fn new(source: BrowserKind) -> Self {
        ImportBundle {
            source,
            profiles: Vec::new(),
            skipped_routing_rules: 0,
            notes: Vec::new(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("{0} has no data on this Mac")]
    NotFound(&'static str),
    #[error("Full Disk Access is needed to read Safari data")]
    NeedsFullDiskAccess,
    #[error("refused to open credential file {0}")]
    Forbidden(String),
    #[error("could not read {path}: {source}")]
    Io {
        path: String,
        source: std::io::Error,
    },
    #[error("could not make a temporary folder: {0}")]
    Scratch(std::io::Error),
    #[error("malformed {what}: {detail}")]
    Malformed { what: &'static str, detail: String },
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
}

impl ImportError {
    /// macOS (or file modes) refused the read: Full Disk Access is the usual cure.
    pub fn is_permission(&self) -> bool {
        match self {
            Self::NeedsFullDiskAccess => true,
            Self::Io { source, .. } => source.kind() == std::io::ErrorKind::PermissionDenied,
            _ => false,
        }
    }

    /// What to tell the person, without paths or titles.
    pub fn plain(&self) -> &'static str {
        match self {
            _ if self.is_permission() => "macOS wouldn't let Onyx read it (Full Disk Access)",
            Self::Sqlite(_) | Self::Io { .. } => {
                "its files were busy or unreadable (quit that browser and try again)"
            }
            Self::Malformed { .. } => "it is in a format Onyx doesn't understand yet",
            Self::Scratch(_) => "Onyx couldn't make a temporary folder in its own data folder",
            Self::Forbidden(_) => "Onyx never reads passwords this way",
            Self::NotFound(_) => "nothing was found",
            Self::NeedsFullDiskAccess => "macOS wouldn't let Onyx read it (Full Disk Access)",
        }
    }
}

pub type Result<T> = std::result::Result<T, ImportError>;
