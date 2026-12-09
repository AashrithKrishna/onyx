//! Per-site camera, microphone and autoplay answers, and the controls that stop a page from
//! spamming prompts. Ported from Nook's `SitePermission.swift` and the media-capture decision in
//! `PageSession+UIDelegate.swift`.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::PathBuf;

use onyx_engine::{Autoplay, MediaKind, MediaRequest};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SitePermission {
    Camera,
    Microphone,
}

/// What to do when a site asks. `Ask` means prompt.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Policy {
    #[default]
    Ask,
    Allow,
    Block,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Decision {
    Grant,
    Deny,
    Prompt,
}

/// The canonical key for a host, so `www.example.com` and `example.com` share one record.
pub fn site_key(host: &str) -> String {
    let lower = host.to_lowercase();
    match lower.strip_prefix("www.") {
        Some(rest) => rest.to_owned(),
        None => lower,
    }
}

/// The permissions a capture request needs.
pub fn needed(kind: MediaKind) -> Vec<SitePermission> {
    match kind {
        MediaKind::Camera => vec![SitePermission::Camera],
        MediaKind::Microphone => vec![SitePermission::Microphone],
        MediaKind::CameraAndMicrophone => vec![SitePermission::Camera, SitePermission::Microphone],
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    #[serde(default)]
    policies: BTreeMap<SitePermission, Policy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    autoplay: Option<Autoplay>,
}

impl Record {
    fn is_empty(&self) -> bool {
        self.policies.is_empty() && self.autoplay.is_none()
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct File {
    schema_version: u32,
    sites: BTreeMap<String, Record>,
}

type Sites = BTreeMap<String, Record>;

/// Changes one site's record, and drops it once it holds nothing (as Nook's `update`).
fn update(sites: &mut Sites, key: String, change: impl FnOnce(&mut Record)) {
    let mut record = sites.remove(&key).unwrap_or_default();
    change(&mut record);
    if !record.is_empty() {
        sites.insert(key, record);
    }
}

/// Stored per-site answers. Answers given with `persist = false` (a private window) live in a
/// session map that `flush` never writes.
pub struct SitePermissions {
    path: PathBuf,
    saved: Sites,
    session: Sites,
    /// What a site with no answer of its own gets (`privacy.autoplay_default`).
    default_autoplay: Autoplay,
}

impl SitePermissions {
    /// A missing or corrupt file opens empty.
    pub fn open(path: PathBuf) -> SitePermissions {
        let saved = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice::<File>(&b).ok())
            .map(|f| f.sites)
            .unwrap_or_default();
        SitePermissions {
            path,
            saved,
            session: Sites::new(),
            default_autoplay: Autoplay::AllowAll,
        }
    }

    fn record(&self, host: &str) -> (Option<&Record>, Option<&Record>) {
        let key = site_key(host);
        (self.session.get(&key), self.saved.get(&key))
    }

    pub fn policy(&self, host: &str, perm: SitePermission) -> Policy {
        let (session, saved) = self.record(host);
        session
            .and_then(|r| r.policies.get(&perm))
            .or_else(|| saved.and_then(|r| r.policies.get(&perm)))
            .copied()
            .unwrap_or_default()
    }

    pub fn autoplay(&self, host: &str) -> Autoplay {
        let (session, saved) = self.record(host);
        session
            .and_then(|r| r.autoplay)
            .or_else(|| saved.and_then(|r| r.autoplay))
            .unwrap_or(self.default_autoplay)
    }

    /// Sets what a site with no answer of its own gets. Sites saved as different keep theirs.
    pub fn set_default_autoplay(&mut self, autoplay: Autoplay) {
        self.default_autoplay = autoplay;
    }

    fn map(&mut self, persist: bool) -> &mut Sites {
        if persist {
            &mut self.saved
        } else {
            &mut self.session
        }
    }

    pub fn set_policy(&mut self, host: &str, perm: SitePermission, policy: Policy, persist: bool) {
        update(self.map(persist), site_key(host), |r| {
            if policy == Policy::Ask {
                r.policies.remove(&perm);
            } else {
                r.policies.insert(perm, policy);
            }
        });
    }

    pub fn set_autoplay(&mut self, host: &str, autoplay: Autoplay, persist: bool) {
        let default = self.default_autoplay;
        update(self.map(persist), site_key(host), |r| {
            r.autoplay = (autoplay != default).then_some(autoplay);
        });
    }

    /// Forgets everything stored for the site, saved and session.
    pub fn reset(&mut self, host: &str) {
        let key = site_key(host);
        self.saved.remove(&key);
        self.session.remove(&key);
    }

    /// Any `Block` denies; every permission allowed grants; anything else prompts.
    pub fn decide(&self, host: &str, needed: &[SitePermission]) -> Decision {
        let policies: Vec<Policy> = needed.iter().map(|p| self.policy(host, *p)).collect();
        if policies.contains(&Policy::Block) {
            Decision::Deny
        } else if !policies.is_empty() && policies.iter().all(|p| *p == Policy::Allow) {
            Decision::Grant
        } else {
            Decision::Prompt
        }
    }

    /// Writes the saved answers (never the session ones).
    pub fn flush(&self) -> io::Result<()> {
        let file = File {
            schema_version: 1,
            sites: self.saved.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&file).map_err(io::Error::other)?;
        onyx_store::atomic::write(&self.path, &bytes)
    }
}

/// Seconds a denied request stays quiet before the site may ask again.
pub const COOLDOWN_SECS: f64 = 30.0;
/// Denials after which a site stops being asked for the rest of the session.
pub const SESSION_DENY_LIMIT: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    Ask,
    Suppress,
}

/// Rate limits prompts per site and set of permissions. In memory only: it resets on relaunch.
#[derive(Default)]
pub struct PromptLimiter {
    denied: HashMap<(String, Vec<SitePermission>), (f64, u32)>,
}

impl PromptLimiter {
    pub fn new() -> PromptLimiter {
        PromptLimiter::default()
    }

    fn key(host: &str, needed: &[SitePermission]) -> (String, Vec<SitePermission>) {
        let mut needed = needed.to_vec();
        needed.sort();
        needed.dedup();
        (site_key(host), needed)
    }

    pub fn check(&self, host: &str, needed: &[SitePermission], now_secs: f64) -> Limit {
        match self.denied.get(&Self::key(host, needed)) {
            Some((_, count)) if *count >= SESSION_DENY_LIMIT => Limit::Suppress,
            Some((last, _)) if now_secs - last < COOLDOWN_SECS => Limit::Suppress,
            _ => Limit::Ask,
        }
    }

    pub fn record_denied(&mut self, host: &str, needed: &[SitePermission], now_secs: f64) {
        let entry = self
            .denied
            .entry(Self::key(host, needed))
            .or_insert((now_secs, 0));
        entry.0 = now_secs;
        entry.1 += 1;
    }
}

/// Pending prompts. One is shown at a time, and only for the selected tab.
pub struct PromptQueue<T> {
    pending: Vec<(Uuid, T)>,
    showing: bool,
}

impl<T> Default for PromptQueue<T> {
    fn default() -> Self {
        PromptQueue {
            pending: Vec::new(),
            showing: false,
        }
    }
}

impl<T> PromptQueue<T> {
    pub fn new() -> PromptQueue<T> {
        PromptQueue::default()
    }

    pub fn push(&mut self, tab: Uuid, item: T) {
        self.pending.push((tab, item));
    }

    /// The next prompt to show, if none is showing and one belongs to the selected tab.
    pub fn next_for(&mut self, selected: Option<Uuid>) -> Option<T> {
        if self.showing {
            return None;
        }
        let i = self
            .pending
            .iter()
            .position(|(t, _)| Some(*t) == selected)?;
        self.showing = true;
        Some(self.pending.remove(i).1)
    }

    /// The shown prompt was answered.
    pub fn finish(&mut self) {
        self.showing = false;
    }

    /// Removes a closed tab's prompts and returns them so each can be denied.
    pub fn cancel_tab(&mut self, tab: Uuid) -> Vec<T> {
        let (gone, keep) = std::mem::take(&mut self.pending)
            .into_iter()
            .partition(|(t, _)| *t == tab);
        self.pending = keep;
        gone.into_iter().map(|(_, item)| item).collect()
    }
}

/// The prompt's title and detail. An embedded frame names both itself and the page it is on.
pub fn prompt_text(req: &MediaRequest) -> (String, String) {
    let what = match req.kind {
        MediaKind::Camera => "your camera",
        MediaKind::Microphone => "your microphone",
        MediaKind::CameraAndMicrophone => "your camera and microphone",
    };
    let origin = req.origin_host.to_lowercase();
    let title = format!("{origin} wants to use {what}");
    let top = req
        .top
        .as_ref()
        .and_then(|u| u.host_str())
        .map(str::to_lowercase);
    let detail = match top {
        Some(top) if site_key(&top) != site_key(&origin) => format!(
            "The request comes from a frame embedded in {top}. Allow it only if you trust both sites."
        ),
        _ => "Allow it only if you trust this site.".to_owned(),
    };
    (title, detail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use SitePermission::{Camera, Microphone};

    fn store() -> (tempfile::TempDir, SitePermissions) {
        let dir = tempfile::tempdir().unwrap();
        let p = SitePermissions::open(dir.path().join("site-permissions.json"));
        (dir, p)
    }

    #[test]
    fn decide_follows_nook_rules() {
        let (_d, mut p) = store();
        p.set_policy("a.test", Camera, Policy::Block, true);
        assert_eq!(p.decide("a.test", &[Camera, Microphone]), Decision::Deny);
        p.set_policy("b.test", Camera, Policy::Allow, true);
        p.set_policy("b.test", Microphone, Policy::Allow, true);
        assert_eq!(p.decide("b.test", &[Camera, Microphone]), Decision::Grant);
        p.set_policy("c.test", Camera, Policy::Allow, true);
        assert_eq!(p.decide("c.test", &[Camera, Microphone]), Decision::Prompt);
        assert_eq!(p.decide("c.test", &[Camera]), Decision::Grant);
        assert_eq!(p.decide("d.test", &[Camera]), Decision::Prompt);
    }

    #[test]
    fn www_and_bare_host_share_a_record() {
        assert_eq!(site_key("WWW.Example.com"), "example.com");
        let (_d, mut p) = store();
        p.set_policy("www.example.com", Camera, Policy::Allow, true);
        assert_eq!(p.policy("example.com", Camera), Policy::Allow);
    }

    #[test]
    fn empty_record_is_removed() {
        let (_d, mut p) = store();
        p.set_policy("a.test", Camera, Policy::Allow, true);
        p.set_policy("a.test", Camera, Policy::Ask, true);
        p.set_autoplay("a.test", Autoplay::Never, true);
        p.set_autoplay("a.test", Autoplay::AllowAll, true);
        assert!(p.saved.is_empty());
    }

    #[test]
    fn persisted_grant_survives_reopen() {
        let (d, mut p) = store();
        p.set_policy("a.test", Camera, Policy::Allow, true);
        p.set_autoplay("a.test", Autoplay::Never, true);
        p.flush().unwrap();
        let again = SitePermissions::open(d.path().join("site-permissions.json"));
        assert_eq!(again.policy("a.test", Camera), Policy::Allow);
        assert_eq!(again.autoplay("a.test"), Autoplay::Never);
    }

    #[test]
    fn session_grant_is_never_written() {
        let (d, mut p) = store();
        p.set_policy("private.test", Camera, Policy::Allow, false);
        assert_eq!(p.policy("private.test", Camera), Policy::Allow);
        p.flush().unwrap();
        let path = d.path().join("site-permissions.json");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("private.test"));
        assert_eq!(
            SitePermissions::open(path).policy("private.test", Camera),
            Policy::Ask
        );
    }

    #[test]
    fn corrupt_file_opens_empty() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("site-permissions.json");
        std::fs::write(&path, b"{not json").unwrap();
        let p = SitePermissions::open(path);
        assert_eq!(p.policy("a.test", Camera), Policy::Ask);
    }

    #[test]
    fn a_global_default_applies_and_a_site_can_differ() {
        let d = tempfile::tempdir().unwrap();
        let mut p = SitePermissions::open(d.path().join("site-permissions.json"));
        p.set_default_autoplay(Autoplay::Never);
        assert_eq!(p.autoplay("a.test"), Autoplay::Never);
        p.set_autoplay("a.test", Autoplay::AllowAll, true);
        assert_eq!(p.autoplay("a.test"), Autoplay::AllowAll);
        assert_eq!(p.autoplay("b.test"), Autoplay::Never);
        // Back to the default drops the record.
        p.set_autoplay("a.test", Autoplay::Never, true);
        assert_eq!(p.autoplay("a.test"), Autoplay::Never);
        assert!(p.saved.is_empty());
    }

    #[test]
    fn autoplay_defaults_to_allow_all() {
        let (_d, p) = store();
        assert_eq!(p.autoplay("a.test"), Autoplay::AllowAll);
    }

    #[test]
    fn file_format_is_versioned() {
        let (d, mut p) = store();
        p.set_policy("a.test", Microphone, Policy::Block, true);
        p.flush().unwrap();
        let v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(d.path().join("site-permissions.json")).unwrap())
                .unwrap();
        assert_eq!(v["schemaVersion"], 1);
        assert_eq!(v["sites"]["a.test"]["policies"]["microphone"], "block");
    }

    #[test]
    fn repeat_request_inside_cooldown_is_suppressed() {
        let mut l = PromptLimiter::new();
        l.record_denied("a.test", &[Camera], 0.0);
        assert_eq!(l.check("a.test", &[Camera], 29.0), Limit::Suppress);
        assert_eq!(l.check("a.test", &[Camera], 31.0), Limit::Ask);
    }

    #[test]
    fn third_denial_suppresses_for_the_session() {
        let mut l = PromptLimiter::new();
        for t in [0.0, 40.0, 80.0] {
            assert_eq!(l.check("a.test", &[Camera], t), Limit::Ask);
            l.record_denied("a.test", &[Camera], t);
        }
        assert_eq!(l.check("a.test", &[Camera], 500.0), Limit::Suppress);
    }

    #[test]
    fn other_host_unaffected() {
        let mut l = PromptLimiter::new();
        l.record_denied("a.test", &[Camera], 0.0);
        assert_eq!(l.check("b.test", &[Camera], 1.0), Limit::Ask);
    }

    #[test]
    fn prompt_waits_for_its_tab() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let mut q = PromptQueue::new();
        q.push(a, 1);
        assert_eq!(q.next_for(Some(b)), None);
        assert_eq!(q.next_for(None), None);
        assert_eq!(q.next_for(Some(a)), Some(1));
    }

    #[test]
    fn one_prompt_at_a_time() {
        let a = Uuid::new_v4();
        let mut q = PromptQueue::new();
        q.push(a, 1);
        q.push(a, 2);
        assert_eq!(q.next_for(Some(a)), Some(1));
        assert_eq!(q.next_for(Some(a)), None);
        q.finish();
        assert_eq!(q.next_for(Some(a)), Some(2));
    }

    #[test]
    fn cancel_tab_returns_pending_so_they_can_be_denied() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let mut q = PromptQueue::new();
        q.push(a, 1);
        q.push(b, 2);
        q.push(a, 3);
        assert_eq!(q.cancel_tab(a), vec![1, 3]);
        assert_eq!(q.next_for(Some(a)), None);
        assert_eq!(q.next_for(Some(b)), Some(2));
    }

    fn req(origin: &str, top: Option<&str>, kind: MediaKind) -> MediaRequest {
        MediaRequest {
            origin_host: origin.into(),
            top: top.map(|t| url::Url::parse(t).unwrap()),
            kind,
        }
    }

    #[test]
    fn prompt_text_names_requesting_origin_and_top_host() {
        let (t, d) = prompt_text(&req(
            "cdn.example",
            Some("https://news.example/"),
            MediaKind::Camera,
        ));
        let both = format!("{t} {d}");
        assert!(both.contains("cdn.example") && both.contains("news.example"));

        let (t, d) = prompt_text(&req(
            "news.example",
            Some("https://news.example/a"),
            MediaKind::Microphone,
        ));
        assert_eq!(format!("{t} {d}").matches("news.example").count(), 1);
        assert!(t.contains("microphone"));

        let (t, _) = prompt_text(&req("a.test", None, MediaKind::CameraAndMicrophone));
        assert!(t.contains("camera and microphone"));
    }
}
