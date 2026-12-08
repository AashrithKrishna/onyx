//! Files and links from other apps: local pages keep their own pictures and styles (also after
//! a sleep, in hidden and oddly named folders, and through links between folders), every kind
//! of file Onyx declares opens in a tab, link files open their address, and Info.plist lists
//! the file types.

use block2::RcBlock;
use objc2::runtime::AnyObject;
use objc2_foundation::{NSError, NSString};
use std::path::{Path, PathBuf};
use uuid::Uuid;

use super::steps::{b, cmd, ctl};
use super::*;

const PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 0x0D, 0x49, 0x48, 0x44, 0x52, 0, 0, 0, 1, 0, 0, 0, 1,
    8, 6, 0, 0, 0, 0x1F, 0x15, 0xC4, 0x89, 0, 0, 0, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0xDA, 0x63, 0xFC, 0xFF,
    0x9F, 0xA1, 0x1E, 0, 0x07, 0x82, 0x02, 0x7F, 0x3D, 0xC8, 0x48, 0xEF, 0, 0, 0, 0, 0x49, 0x45, 0x4E, 0x44,
    0xAE, 0x42, 0x60, 0x82,
];
// A web archive of `<title>Archived</title>` (the main resource only).
const WEBARCHIVE: &str = r#"<?xml version="1.0" encoding="UTF-8"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd"><plist version="1.0"><dict><key>WebMainResource</key><dict><key>WebResourceData</key><data>PGh0bWw+PGhlYWQ+PHRpdGxlPkFyY2hpdmVkPC90aXRsZT48L2hlYWQ+PGJvZHk+aGk8L2JvZHk+PC9odG1sPg==</data><key>WebResourceFrameName</key><string></string><key>WebResourceMIMEType</key><string>text/html</string><key>WebResourceTextEncodingName</key><string>UTF-8</string><key>WebResourceURL</key><string>https://archived.example/</string></dict></dict></plist>"#;

fn root() -> PathBuf {
    std::env::temp_dir().join(format!("onyx-lf-{}", std::process::id()))
}

/// A page with a stylesheet and a picture beside it, plus a link to `link`.
fn site(dir: &Path, title: &str, links: &str) {
    let _ = std::fs::create_dir_all(dir);
    let html = format!(
        "<html><head><title>{title}</title><link rel=stylesheet href=style.css></head><body>\
         <img id=i src=img.png>{links}</body></html>"
    );
    let _ = std::fs::write(dir.join("page.html"), html);
    let _ = std::fs::write(dir.join("style.css"), "body{background:rgb(1,2,3)}");
    let _ = std::fs::write(dir.join("img.png"), PNG);
}

fn furl(p: &Path) -> String {
    url::Url::from_file_path(p).map(|u| u.to_string()).unwrap_or_default()
}

fn tabs_with_url(part: &str) -> usize {
    let c = ctl();
    let c = c.borrow();
    c.tree().items.iter().filter(|i| i.deleted_at.is_none() && i.url().is_some_and(|u| u.as_str().contains(part))).count()
}

fn tab_of(marker: &str) -> Option<Uuid> {
    let c = ctl();
    let c = c.borrow();
    c.tree()
        .items
        .iter()
        .find(|i| {
            i.deleted_at.is_none()
                && i.url().is_some_and(|u| u.to_file_path().is_ok_and(|p| p.to_string_lossy().contains(marker)))
        })
        .map(|i| i.id)
}

/// Runs `js` in tab `id`'s page (shown or not); the answer lands in `strs[key]`.
fn eval_tab(key: &'static str, id: Option<Uuid>, js: &str) {
    with(|r| r.strs.remove(key));
    let page = id.and_then(|id| b().pages.borrow().get(id));
    let Some(p) = page else {
        with(|r| r.strs.insert(key, "<no page>".into()));
        return;
    };
    let block = RcBlock::new(move |res: *mut AnyObject, _e: *mut NSError| {
        // SAFETY: WebKit passes the result object or nil.
        let text = unsafe { res.as_ref() }
            .and_then(|o| o.downcast_ref::<NSString>().map(|s| s.to_string()).or_else(|| Some(format!("{o:?}"))))
            .unwrap_or_default();
        with(|r| r.strs.insert(key, text));
    });
    // SAFETY: the block lives until WebKit calls it on the main thread.
    unsafe { p.web_view().evaluateJavaScript_completionHandler(&NSString::from_str(js), Some(&block)) };
}

const LOOK: &str = "document.title + '|' + getComputedStyle(document.body).backgroundColor + '|' + document.getElementById('i').naturalWidth";

pub fn steps() -> Vec<Step> {
    let mut v = vec![
        step("local files", "open four local sites at once, in odd folders", 3000, || {
            let r = root();
            let _ = std::fs::remove_dir_all(&r);
            let two = r.join("two");
            site(&r.join("sp ace %41 \u{fc}\u{e9}"), "Spaced", "");
            site(&r.join(".hidden dir"), "Hidden", "");
            site(&two, "Two", "");
            let http = url("/p?t=FromFile").to_string();
            let links = format!(
                "<a id=l href=\"{}\">go</a><a id=h href=\"{http}\">web</a>",
                furl(&two.join("page.html"))
            );
            site(&r.join("one"), "One", &links);
            let urls: Vec<String> = ["sp ace %41 \u{fc}\u{e9}", ".hidden dir", "one"]
                .iter()
                .map(|d| furl(&r.join(d).join("page.html")))
                .collect();
            b().open_urls(&urls);
            pass("asked")
        }),
        step("local files", "a tab opened for each", 100, || {
            let ok = ["sp ace %41", ".hidden dir", "/one/"].iter().all(|m| tab_of(m).is_some());
            if let Some(t) = tab_of("/one/") {
                set_id("lf-one", t);
            }
            expect(ok, "three tabs", "a local page didn't get a tab")
        }),
    ];
    for (name, marker) in [("spaces, a percent sign and unicode", "sp ace %41"), ("a hidden folder", ".hidden dir")] {
        v.push(step("local files", name, 2500, move || {
            if let Some(t) = tab_of(marker) {
                cmd(&format!("select:{t}"));
            }
            pass("selected")
        }));
        v.push(step("local files", "asking the page", 300, move || {
            eval_tab("lf-look", tab_of(marker), LOOK);
            pass("asked")
        }));
        v.push(step("local files", "pictures and styles load", 1200, move || {
            let t = got_key("lf-look");
            settle(t.ends_with("|rgb(1, 2, 3)|1"), t, || eval_tab("lf-look", tab_of(marker), LOOK))
        })
        .retry(4));
    }
    v.push(step("local files", "leave the hidden-folder page", 1500, || {
        let Some(other) = id("lf-one") else { return fail("no tab") };
        cmd(&format!("select:{other}"));
        pass("left")
    }));
    v.push(step("local files", "put it to sleep", 2500, || {
        let Some(t) = tab_of(".hidden dir") else { return fail("no tab") };
        cmd(&format!("sleep:{t}"));
        pass("asked")
    }));
    v.push(step("local files", "it is asleep, then wake it", 100, || {
        let Some(t) = tab_of(".hidden dir") else { return fail("no tab") };
        let asleep = !b().is_awake(t);
        cmd(&format!("select:{t}"));
        expect(asleep, "slept, now waking", "the tab never went to sleep")
    }));
    v.push(step("local files", "after waking", 3000, || {
        eval_tab("lf-look", tab_of(".hidden dir"), LOOK);
        pass("asked")
    }));
    v.push(step("local files", "a woken local page still has its pictures and styles", 600, || {
        let t = got_key("lf-look");
        settle(t == "Hidden|rgb(1, 2, 3)|1", t, || eval_tab("lf-look", tab_of(".hidden dir"), LOOK))
    })
    .retry(4));
    v.push(step("local files", "click a link to a page in another folder", 2500, || {
        let Some(t) = id("lf-one") else { return fail("no tab") };
        cmd(&format!("select:{t}"));
        pass("selected")
    }));
    v.push(step("local files", "clicking", 1000, || {
        eval_tab("lf-x", id("lf-one"), "document.getElementById('l').click(); 'clicked'");
        pass("asked")
    }));
    v.push(step("local files", "evaluate the other folder's page", 2500, || {
        eval_tab("lf-look", id("lf-one"), LOOK);
        pass("asked")
    }));
    v.push(step("local files", "a link between folders keeps the new page's own files", 800, || {
        let t = got_key("lf-look");
        settle(t == "Two|rgb(1, 2, 3)|1", t, || eval_tab("lf-look", id("lf-one"), LOOK))
    })
    .retry(4));
    v.push(step("local files", "Back to the first folder's page", 100, || {
        eval_tab("lf-x", id("lf-one"), "history.back(); 'back'");
        pass("asked")
    }));
    v.push(step("local files", "after Back", 2500, || {
        eval_tab("lf-look", id("lf-one"), LOOK);
        pass("asked")
    }));
    v.push(step("local files", "Back shows the page with its files", 800, || {
        let t = got_key("lf-look");
        settle(t == "One|rgb(1, 2, 3)|1", t, || eval_tab("lf-look", id("lf-one"), LOOK))
    })
    .retry(4));
    v.push(step("local files", "Forward again", 100, || {
        eval_tab("lf-x", id("lf-one"), "history.forward(); 'fwd'");
        pass("asked")
    }));
    v.push(step("local files", "after Forward", 2500, || {
        eval_tab("lf-look", id("lf-one"), LOOK);
        pass("asked")
    }));
    v.push(step("local files", "Forward shows the other folder's page with its files", 800, || {
        let t = got_key("lf-look");
        settle(t == "Two|rgb(1, 2, 3)|1", t, || eval_tab("lf-look", id("lf-one"), LOOK))
    })
    .retry(4));
    v.push(step("local files", "a local page's link to the web", 100, || {
        eval_tab("lf-x", id("lf-one"), "history.back(); 'b'");
        pass("back")
    }));
    v.push(step("local files", "click the web link", 2500, || {
        eval_tab("lf-x", id("lf-one"), "document.getElementById('h').click(); 'clicked'");
        pass("asked")
    }));
    v.push(step("local files", "the web link opened", 2500, || {
        eval_tab("lf-look", id("lf-one"), "location.href");
        pass("asked")
    }));
    v.push(step("local files", "web page loaded from a local page", 600, || {
        let t = got_key("lf-look");
        settle(t.starts_with("http://127.0.0.1:") && t.contains("FromFile"), t, || {
            eval_tab("lf-look", id("lf-one"), "location.href")
        })
    })
    .retry(4));
    v.push(step("local files", "the page of a folder the user typed in the bar opens", 100, || {
        let p = root().join("two/page.html");
        match onyx_core::url_input::interpret(p.to_str().unwrap_or(""), "https://x/?q={q}") {
            onyx_core::url_input::Navigation::Go(u) => expect(u.scheme() == "file", u.to_string(), u.to_string()),
            o => fail(format!("{o:?}")),
        }
    }));
    v.extend(file_types());
    v
}

const KEYS: [&str; 9] = ["k0", "k1", "k2", "k3", "k4", "k5", "k6", "k7", "k8"];

/// A check on an answer that may not have landed yet: on a miss it asks again, and the step's
/// retries look at the fresh answer.
fn settle(ok: bool, shown: String, redo: impl FnOnce()) -> Outcome {
    if ok {
        pass(shown)
    } else {
        redo();
        fail(shown)
    }
}

fn got_key(key: &'static str) -> String {
    with(|r| r.strs.get(key).cloned().unwrap_or_else(|| "<no answer>".into()))
}

/// (file name, contents, the content type WebKit should report)
fn kinds() -> Vec<(&'static str, Vec<u8>, &'static str)> {
    vec![
        ("a.htm", b"<title>x</title>hi".to_vec(), "text/html"),
        ("a.shtml", b"<title>x</title>hi".to_vec(), "text/html"),
        ("a.xhtml", b"<html xmlns=\"http://www.w3.org/1999/xhtml\"><head><title>x</title></head><body>hi</body></html>".to_vec(), "application/xhtml+xml"),
        ("a.png", PNG.to_vec(), "image/png"),
        ("a.svg", b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"/>".to_vec(), "image/svg+xml"),
        ("a.txt", b"hello".to_vec(), "text/plain"),
        ("a.xml", b"<a><b/></a>".to_vec(), "xml"),
        ("a.json", b"{\"a\":1}".to_vec(), "json"),
        ("a.webarchive", WEBARCHIVE.as_bytes().to_vec(), "text/html"),
    ]
}

fn file_types() -> Vec<Step> {
    let mut v = vec![step("local files", "open one of every file type at once", 3500, || {
        let d = root().join("types");
        let _ = std::fs::create_dir_all(&d);
        let urls: Vec<String> = kinds()
            .into_iter()
            .map(|(n, bytes, _)| {
                let _ = std::fs::write(d.join(n), bytes);
                furl(&d.join(n))
            })
            .collect();
        b().open_urls(&urls);
        pass("asked")
    })];
    for (i, (name, _, want)) in kinds().into_iter().enumerate() {
        let key: &'static str = KEYS[i];
        v.push(step("local files", name, 2000, move || {
            if let Some(t) = tab_of(&format!("types/{name}")) {
                cmd(&format!("select:{t}"));
            }
            pass("selected")
        }));
        v.push(step("local files", "asking the page", 300, move || {
            eval_tab(key, tab_of(&format!("types/{name}")), "document.contentType + '|' + document.title");
            pass("asked")
        }));
        v.push(step("local files", "opened with the right kind of page", 800, move || {
            let got = got_key(key);
            let ok = got.to_ascii_lowercase().contains(want) && (name != "a.webarchive" || got.ends_with("|Archived"));
            settle(ok, format!("{name}: {got}"), || {
                eval_tab(key, tab_of(&format!("types/{name}")), "document.contentType + '|' + document.title")
            })
        })
        .retry(4));
    }
    v.push(step("local files", "link files: .webloc, .url and .inetloc open their address", 3000, || {
        let d = root().join("links");
        let _ = std::fs::create_dir_all(&d);
        let target = url("/p?t=LinkFile").to_string();
        let plist = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict><key>URL</key><string>{target}</string></dict></plist>");
        let _ = std::fs::write(d.join("a.webloc"), &plist);
        let _ = std::fs::write(d.join("a.inetloc"), &plist);
        let _ = std::fs::write(d.join("a.url"), format!("[InternetShortcut]\r\nURL={target}\r\n"));
        let _ = std::fs::write(d.join("bad.webloc"), "not a plist");
        clear_hits();
        b().open_urls(&["a.webloc", "a.inetloc", "a.url", "bad.webloc"].map(|n| furl(&d.join(n))));
        pass("asked")
    }));
    v.push(step("local files", "each good link file loaded its page, the bad one showed a message", 1500, || {
        let n = tabs_with_url("t=LinkFile");
        let toast = crate::features::window::normal()
            .map(|b| format!("{:?}", b.window.contentView().map(|v| super::steps::texts(&v))))
            .unwrap_or_default();
        expect(n >= 3 && toast.contains("no web address"), format!("{n} tabs, message shown"), format!("{n} tabs; texts {toast}"))
    }));
    v.push(step("local files", "http links from other apps open as tabs", 100, || {
        clear_hits();
        b().open_urls(&[url("/p?t=ExtA").to_string(), url("/p?t=ExtB").to_string()]);
        pass("asked")
    }));
    v.push(step("local files", "both opened as tabs", 2500, || {
        let (a, bb) = (tabs_with_url("t=ExtA"), tabs_with_url("t=ExtB"));
        expect(a == 1 && bb == 1, "two tabs", format!("{a} {bb}"))
    }));
    v.push(step("local files", "Info.plist declares the file types", 100, || {
        let Ok(text) = std::fs::read_to_string(
            std::env::current_exe().ok().and_then(|e| e.parent()?.parent().map(|p| p.join("Info.plist"))).unwrap_or_default(),
        ) else {
            return skip("no bundle Info.plist (not run from a bundle)");
        };
        let missing: Vec<&str> = [
            "com.apple.webarchive", "public.image", "public.svg-image", "public.plain-text", "public.xml", "public.json",
            "public.html", "com.adobe.pdf", "com.apple.generic-internet-location",
        ]
        .into_iter()
        .filter(|u| !text.contains(u))
        .collect();
        expect(missing.is_empty(), "all declared", format!("missing {missing:?}"))
    }));
    v.push(step("local files", "clean up", 100, || {
        let _ = std::fs::remove_dir_all(root());
        pass("removed")
    }));
    v
}
