//! "Add to Onyx" on a Chrome Web Store extension page: download, show the permissions, then
//! install into every profile's controller. Downloads and unpacking run off the main thread.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use objc2::rc::{Retained, Weak};
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::{
    NSAccessibility,NSAlert, NSAlertStyle, NSButton};
use objc2_foundation::NSString;
use onyx_extensions_mac::{crx, webstore};

use super::toolbar::Target;
use super::{existing, runs_extensions};

const TITLE: &str = "Add to Onyx";

thread_local! {
    static BUTTONS: RefCell<Vec<Weak<NSButton>>> = const { RefCell::new(Vec::new()) };
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

/// The extension ID on a Chrome Web Store detail page
/// (`https://chromewebstore.google.com/detail/<name>/<id>`), else `None`.
pub fn store_id(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    if url.scheme() != "https" || url.host_str() != Some("chromewebstore.google.com") {
        return None;
    }
    let mut parts = url.path_segments()?.filter(|s| !s.is_empty());
    if parts.next() != Some("detail") {
        return None;
    }
    let id = parts.next_back()?;
    crx::is_valid_id(id).then(|| id.to_owned())
}

/// The front window's shown page, if it's a store page, as (ID, page title).
fn front_store_page() -> Option<(String, String)> {
    let b = crate::features::window::browser()?;
    if !runs_extensions(&b) {
        return None;
    }
    let page = b.shown_page()?;
    // SAFETY: getters on the main thread.
    let (url, title) = unsafe {
        let v = page.web_view();
        (v.URL()?.absoluteString()?.to_string(), v.title().map(|t| t.to_string()).unwrap_or_default())
    };
    let name = title.trim_end_matches(" - Chrome Web Store").trim().to_owned();
    Some((store_id(&url)?, name))
}

/// This window's "Add to Onyx" button, hidden unless a store page is shown.
pub(super) fn button(mtm: MainThreadMarker, target: &Target) -> Retained<NSButton> {
    // SAFETY: `Target` implements `addToOnyx:` and lives for the app's lifetime.
    let b = unsafe {
        NSButton::buttonWithTitle_target_action(&NSString::from_str(TITLE), Some(target), Some(sel!(addToOnyx:)), mtm)
    };
    b.setAccessibilityLabel(Some(&NSString::from_str("Add this extension to Onyx")));
    BUTTONS.with(|s| s.borrow_mut().push(Weak::from_retained(&b)));
    refresh();
    b
}

/// Shows "Add to Onyx" in the front window when its page is a store page.
pub(super) fn refresh() {
    let show = front_store_page().is_some() && !BUSY.get();
    let front = crate::features::window::browser();
    BUTTONS.with(|s| {
        s.borrow_mut().retain(|w| w.load().is_some());
        for b in s.borrow().iter().filter_map(Weak::load) {
            let in_front = b.window().is_some_and(|w| front.as_ref().is_some_and(|f| *w == *f.window));
            b.setHidden(!(show && in_front));
        }
    });
}

fn alert(mtm: MainThreadMarker, title: &str, text: &str) {
    crate::features::window::sheet::notice(mtm, title, Some(text));
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Downloads the shown store page's extension, asks, then installs it.
pub(super) fn start() {
    let Some((id, name)) = front_store_page() else { return };
    let Some(data_dir) = crate::context::context().map(|cx| cx.data_dir.clone()) else { return };
    BUSY.set(true);
    refresh();
    std::thread::spawn(move || {
        let fetched = webstore::download(&id).and_then(|crx| Ok((webstore::read_manifest(&crx)?, crx)));
        dispatch2::DispatchQueue::main().exec_async(move || {
            let mtm = MainThreadMarker::new().expect("main queue");
            let (manifest, crx) = match fetched {
                Ok(f) => f,
                Err(e) => {
                    BUSY.set(false);
                    refresh();
                    alert(mtm, "Couldn't download the extension", &e.to_string());
                    return;
                }
            };
            let lines = webstore::describe_permissions(&manifest);
            let mut text = String::from("It can:");
            for l in &lines {
                text.push_str("\n• ");
                text.push_str(l);
            }
            if lines.is_empty() {
                text = "It asks for no special permissions.".into();
            }
            let a = NSAlert::new(mtm);
            a.setAlertStyle(NSAlertStyle::Informational);
            let shown = if name.is_empty() { "this extension".to_owned() } else { format!("“{name}”") };
            a.setMessageText(&NSString::from_str(&format!("Add {shown} to Onyx?")));
            a.setInformativeText(&NSString::from_str(&text));
            a.addButtonWithTitle(&NSString::from_str("Add extension"));
            a.addButtonWithTitle(&NSString::from_str("Cancel"));
            crate::features::window::sheet::alert(&a, mtm, move |response| {
                // NSAlertFirstButtonReturn.
                if response != 1000 {
                    BUSY.set(false);
                    refresh();
                    return;
                }
                std::thread::spawn(move || {
                    let installed = webstore::install_crx(&data_dir, &id, &crx, now());
                    dispatch2::DispatchQueue::main().exec_async(move || {
                        let mtm = MainThreadMarker::new().expect("main queue");
                        BUSY.set(false);
                        refresh();
                        match installed {
                            Ok(i) => {
                                if let Some(c) = existing() {
                                    c.install(&i);
                                }
                            }
                            Err(e) => alert(mtm, "Couldn't install the extension", &e.to_string()),
                        }
                    });
                });
            });
        });
    });
}

type Done = Rc<dyn Fn(Vec<String>, usize)>;

thread_local! {
    /// What runs with the result of the install in progress (the welcome tour's step).
    static DONE: RefCell<Option<Done>> = const { RefCell::new(None) };
}

fn finish(installed: Vec<String>, failed: usize) {
    if let Some(done) = DONE.with(|d| d.borrow_mut().take()) {
        done(installed, failed);
    }
}

/// The one question for a batch: each extension with what it can do.
pub fn describe_batch(items: &[(String, Vec<String>)]) -> String {
    items
        .iter()
        .map(|(name, lines)| {
            let what = if lines.is_empty() { "no special permissions".to_owned() } else { lines.join("; ") };
            format!("• {name}: {what}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Downloads each of `ids` (Web Store id, name), asks once with every extension's permissions,
/// and installs them all if the person agrees. `done` gets the ids added and how many were not
/// (failed, or declined).
pub(super) fn install_many(ids: Vec<(String, String)>, done: Done) {
    let Some(data_dir) = crate::context::context().map(|cx| cx.data_dir.clone()) else {
        return done(vec![], ids.len());
    };
    if ids.is_empty() || DONE.with(|d| d.borrow().is_some()) {
        return done(vec![], ids.len());
    }
    DONE.with(|d| *d.borrow_mut() = Some(done));
    std::thread::spawn(move || {
        let mut got = Vec::new();
        let mut failed = 0;
        for (id, name) in ids {
            match webstore::download(&id).and_then(|crx| Ok((webstore::read_manifest(&crx)?, crx))) {
                Ok((manifest, crx)) => got.push((id, name, manifest, crx)),
                Err(_) => failed += 1,
            }
        }
        dispatch2::DispatchQueue::main().exec_async(move || {
            let mtm = MainThreadMarker::new().expect("main queue");
            if got.is_empty() {
                return finish(vec![], failed);
            }
            let shown: Vec<(String, Vec<String>)> =
                got.iter().map(|(_, n, m, _)| (n.clone(), webstore::describe_permissions(m))).collect();
            let a = NSAlert::new(mtm);
            a.setAlertStyle(NSAlertStyle::Informational);
            a.setMessageText(&NSString::from_str(&format!("Add {} extension{} to Onyx?", got.len(), if got.len() == 1 { "" } else { "s" })));
            a.setInformativeText(&NSString::from_str(&describe_batch(&shown)));
            a.addButtonWithTitle(&NSString::from_str("Add extensions"));
            a.addButtonWithTitle(&NSString::from_str("Cancel"));
            crate::features::window::sheet::alert(&a, mtm, move |response| {
                if response != 1000 {
                    return finish(vec![], failed + got.len());
                }
                std::thread::spawn(move || {
                    let results: Vec<_> = got.iter().map(|(id, _, _, crx)| webstore::install_crx(&data_dir, id, crx, now())).collect();
                    dispatch2::DispatchQueue::main().exec_async(move || {
                        let mut installed = Vec::new();
                        let mut failed = failed;
                        for r in results {
                            match r {
                                Ok(i) => {
                                    if let Some(c) = existing() {
                                        c.install(&i);
                                    }
                                    installed.push(i.id);
                                }
                                Err(_) => failed += 1,
                            }
                        }
                        finish(installed, failed);
                    });
                });
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::{describe_batch, store_id};

    #[test]
    fn the_batch_question_lists_each_extension_with_its_permissions() {
        let text = describe_batch(&[
            ("uBlock Origin".into(), vec!["Block content on any page".into(), "Show notifications".into()]),
            ("Dark Reader".into(), vec![]),
        ]);
        assert_eq!(
            text,
            "• uBlock Origin: Block content on any page; Show notifications\n• Dark Reader: no special permissions"
        );
    }

    #[test]
    fn store_ids_come_from_detail_pages_only() {
        let bw = "nngceckbapebfimnlniiiahkandclblb";
        assert_eq!(
            store_id(&format!("https://chromewebstore.google.com/detail/bitwarden-password-manager/{bw}")).as_deref(),
            Some(bw)
        );
        assert_eq!(store_id(&format!("https://chromewebstore.google.com/detail/{bw}?hl=en")).as_deref(), Some(bw));
        assert_eq!(store_id(&format!("https://evil.example/detail/x/{bw}")), None);
        assert_eq!(store_id(&format!("http://chromewebstore.google.com/detail/x/{bw}")), None);
        assert_eq!(store_id("https://chromewebstore.google.com/detail/x/NOTANID"), None);
        assert_eq!(store_id("https://chromewebstore.google.com/category/extensions"), None);
    }
}
