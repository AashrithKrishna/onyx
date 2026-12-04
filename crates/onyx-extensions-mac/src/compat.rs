//! Puts Onyx's compatibility shim first in every context of a store-built package. Ported from
//! Nook's `ExtensionCompatPatcher.swift`. Safe to repeat: it runs at install and at every launch.
//!
//! The native compat bridge (offscreen, identity, sidePanel…) isn't ported yet, so the patcher
//! never adds `nativeMessaging` and the shim never believes it owns that channel.

use std::fs;
use std::path::{Component, Path, PathBuf};

use serde_json::{Value, json};

pub const SHIM_FILE: &str = "onyx_compat.js";
pub const WORKER_FILE: &str = "onyx_compat_worker.js";
pub const STATE_FILE: &str = "onyx_compat.json";
const SHIM: &str = include_str!("shim.js");
const MAX_EMPTY_SCRIPTS: usize = 64;
const MAX_PAGE_BYTES: u64 = 4 << 20;

fn page_tag() -> String {
    format!("<script src=\"/{SHIM_FILE}\"></script>")
}

/// Patch the package at `root` whose parsed manifest is `manifest`. Returns true when the
/// manifest changed; the caller writes it back.
pub fn patch(manifest: &mut Value, root: &Path) -> bool {
    let mut empty = empty_scripts(root);
    // The shim file is written last and marks the package as walked.
    if !root.join(SHIM_FILE).exists() {
        // A record that is here before Onyx's first pass is the package's own, and says nothing.
        if let Some(record) = location(STATE_FILE, root) {
            let _ = fs::remove_file(record);
        }
        patch_pages(root, &named_pages(manifest));
        empty = find_empty_scripts(root);
    }
    let mut changed = patch_background(manifest, root);
    changed |= patch_content_scripts(manifest);
    if !empty.is_empty() {
        write(
            &json!({ "emptyScripts": empty }).to_string(),
            STATE_FILE,
            root,
        );
    }
    let text = SHIM
        .replace("__ONYX_IDENTITY__", "chrome")
        .replace("__ONYX_OWNS_CHANNEL__", "false")
        .replace(
            "__ONYX_BACKGROUND_SHIM__",
            if background_has_shim(manifest, root) {
                "true"
            } else {
                "false"
            },
        )
        .replace(
            "'__ONYX_EMPTY_SCRIPTS__'",
            &Value::String(json!(empty).to_string()).to_string(),
        );
    write(&text, SHIM_FILE, root);
    changed
}

/// The scripts Onyx recorded as empty on its first pass.
fn empty_scripts(root: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(root.join(STATE_FILE)) else {
        return Vec::new();
    };
    let state: Value = serde_json::from_str(&text).unwrap_or_default();
    state["emptyScripts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|s| s.len() <= 512)
        .take(MAX_EMPTY_SCRIPTS)
        .map(str::to_owned)
        .collect()
}

// Background

fn patch_background(manifest: &mut Value, root: &Path) -> bool {
    let Some(background) = manifest
        .get_mut("background")
        .and_then(Value::as_object_mut)
    else {
        return false;
    };
    let mut changed = false;
    let worker = background
        .get("service_worker")
        .and_then(Value::as_str)
        .map(package_path);
    if let Some(worker) = worker.filter(|w| !w.is_empty() && file_name(w) != WORKER_FILE) {
        let dir = worker.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        let wrapper = if dir.is_empty() {
            WORKER_FILE.to_owned()
        } else {
            format!("{dir}/{WORKER_FILE}")
        };
        let shim = js_string(&format!("/{SHIM_FILE}"));
        let original = js_string(&format!("./{}", file_name(&worker)));
        // A classic worker survives a shim that fails to load. A module's imports are all or nothing.
        let source = if background.get("type").and_then(Value::as_str) == Some("module") {
            format!("import {shim};\nimport {original};\n")
        } else {
            format!("try {{ importScripts({shim}); }} catch (e) {{}}\nimportScripts({original});\n")
        };
        // The manifest points at the wrapper only once it is on disk, inside the package.
        if write(&source, &wrapper, root) {
            background.insert("service_worker".into(), Value::String(wrapper));
            changed = true;
        }
    }
    if let Some(scripts) = background.get_mut("scripts").and_then(Value::as_array_mut)
        && let Some(first) = scripts.first().and_then(Value::as_str)
        && package_path(first) != SHIM_FILE
    {
        scripts.insert(0, Value::String(SHIM_FILE.into()));
        changed = true;
    }
    changed
}

/// True when the background loads the shim, so content scripts wait for it.
fn background_has_shim(manifest: &Value, root: &Path) -> bool {
    let background = &manifest["background"];
    if let Some(worker) = background["service_worker"].as_str() {
        return file_name(&package_path(worker)) == WORKER_FILE;
    }
    if let Some(first) = background["scripts"].get(0).and_then(Value::as_str) {
        return package_path(first) == SHIM_FILE;
    }
    background["page"]
        .as_str()
        .and_then(|page| location(&package_path(page), root))
        .and_then(|url| fs::read_to_string(url).ok())
        .is_some_and(|html| html.contains(&page_tag()))
}

// Content scripts

fn patch_content_scripts(manifest: &mut Value) -> bool {
    let Some(entries) = manifest
        .get_mut("content_scripts")
        .and_then(Value::as_array_mut)
    else {
        return false;
    };
    let mut changed = false;
    for entry in entries {
        // The MAIN world is the site's own. The shim never runs there.
        let main_world = entry["world"]
            .as_str()
            .is_some_and(|w| w.eq_ignore_ascii_case("MAIN"));
        let Some(scripts) = entry.get_mut("js").and_then(Value::as_array_mut) else {
            continue;
        };
        let first = scripts.first().and_then(Value::as_str).map(package_path);
        if main_world || first.is_none_or(|f| f == SHIM_FILE) {
            continue;
        }
        scripts.insert(0, Value::String(SHIM_FILE.into()));
        changed = true;
    }
    changed
}

// Pages

/// The HTML files the manifest itself loads as pages, as lowercased package paths.
fn named_pages(m: &Value) -> Vec<String> {
    let mut pages: Vec<&Value> = vec![
        &m["background"]["page"],
        &m["action"]["default_popup"],
        &m["browser_action"]["default_popup"],
        &m["page_action"]["default_popup"],
        &m["options_page"],
        &m["options_ui"]["page"],
        &m["devtools_page"],
        &m["side_panel"]["default_path"],
        &m["sidebar_action"]["default_panel"],
    ];
    pages.extend(
        m["chrome_url_overrides"]
            .as_object()
            .into_iter()
            .flat_map(|o| o.values()),
    );
    pages.extend(m["sandbox"]["pages"].as_array().into_iter().flatten());
    pages
        .into_iter()
        .filter_map(Value::as_str)
        // `popup.html?tab=1#x` names the file popup.html.
        .map(|p| package_path(p.split(['?', '#']).next().unwrap_or("")).to_lowercase())
        .collect()
}

fn patch_pages(root: &Path, named: &[String]) {
    for (path, rel) in package_files(root) {
        let lower = rel.to_lowercase();
        if !(lower.ends_with(".html") || lower.ends_with(".htm"))
            || fs::metadata(&path).map_or(true, |m| m.len() >= MAX_PAGE_BYTES)
        {
            continue;
        }
        if let Ok(html) = fs::read_to_string(&path)
            && let Some(patched) = page_with_shim(&html, named.contains(&lower))
        {
            write(&patched, &rel, root);
        }
    }
}

/// `html` with the shim as the first script its head runs, or `None` to leave the file alone:
/// it already has the tag, or it's a fragment the manifest doesn't name.
pub fn page_with_shim(html: &str, named: bool) -> Option<String> {
    let tag = page_tag();
    if html.contains(&tag) {
        return None;
    }
    // Ahead of the doctype the tag would put the page in quirks mode, so that is the last resort.
    for name in ["<head", "<html", "<!doctype"] {
        if let Some(end) = tag_end(html, name) {
            return Some(format!("{}{tag}{}", &html[..end], &html[end..]));
        }
    }
    named.then(|| format!("{tag}{html}"))
}

/// The byte just past the first `<name>` or `<name …>` tag, case-insensitive.
fn tag_end(html: &str, name: &str) -> Option<usize> {
    let lower = html.to_ascii_lowercase();
    let mut from = 0;
    while let Some(at) = lower[from..].find(name).map(|i| i + from) {
        let after = at + name.len();
        let next = lower.as_bytes().get(after).copied();
        // `<header>` is not `<head>`; the doctype may be followed by anything.
        if name == "<!doctype" || matches!(next, Some(b'>' | b' ' | b'\t' | b'\n' | b'\r')) {
            return lower[after..].find('>').map(|i| after + i + 1);
        }
        from = after;
    }
    None
}

/// Package paths of the scripts that hold only white space.
fn find_empty_scripts(root: &Path) -> Vec<String> {
    let mut found: Vec<String> = package_files(root)
        .into_iter()
        .filter(|(path, rel)| {
            rel.to_lowercase().ends_with(".js")
                && rel.len() <= 512
                && fs::metadata(path).is_ok_and(|m| m.len() <= 16)
                && fs::read_to_string(path).is_ok_and(|t| t.trim().is_empty())
        })
        .map(|(_, rel)| rel)
        .collect();
    found.sort();
    found.truncate(MAX_EMPTY_SCRIPTS);
    found
}

/// Every regular file under `root` (symlinks not followed), with its `/`-separated package path.
fn package_files(root: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() {
                stack.push(path);
            } else if kind.is_file()
                && let Ok(rel) = path.strip_prefix(root)
            {
                let rel = rel.to_string_lossy().replace('\\', "/");
                out.push((path, rel));
            }
        }
    }
    out
}

// Helpers

/// A manifest path as a plain relative path: no leading `./` or `/`.
fn package_path(path: &str) -> String {
    let mut p = path.replace('\\', "/");
    loop {
        if let Some(rest) = p.strip_prefix("./") {
            p = rest.to_owned();
        } else if let Some(rest) = p.strip_prefix('/') {
            p = rest.to_owned();
        } else {
            return p;
        }
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn js_string(s: &str) -> String {
    Value::String(s.to_owned()).to_string()
}

/// Where `path` is inside the package, or `None` when it would leave it through `..` or a
/// symlinked folder. The manifest is the package's own word and doesn't get to say where Onyx
/// writes.
fn location(path: &str, root: &Path) -> Option<PathBuf> {
    let rel = Path::new(path);
    if path.is_empty() || rel.components().any(|c| !matches!(c, Component::Normal(_))) {
        return None;
    }
    let url = root.join(rel);
    let package = root.canonicalize().ok()?;
    let folder = url.parent()?.canonicalize().ok()?;
    folder.starts_with(&package).then_some(url)
}

/// The one place the patcher writes. True when the file holds `text` afterwards; a file that
/// already does is not touched, so a relaunch changes nothing.
fn write(text: &str, path: &str, root: &Path) -> bool {
    let Some(url) = location(path, root) else {
        return false;
    };
    if fs::read_to_string(&url).is_ok_and(|t| t == text) {
        return true;
    }
    // A symlink at the target itself would redirect the write; replace it rather than follow.
    if fs::symlink_metadata(&url).is_ok_and(|m| m.file_type().is_symlink()) {
        let _ = fs::remove_file(&url);
    }
    onyx_store::atomic::write(&url, text.as_bytes()).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (name, body) in files {
            let p = dir.path().join(name);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, body).unwrap();
        }
        dir
    }

    #[test]
    fn worker_gets_wrapper() {
        let pkg = package(&[("bg/background.js", "1")]);
        let mut m = json!({"background": {"service_worker": "bg/background.js"}});
        assert!(patch(&mut m, pkg.path()));
        assert_eq!(
            m["background"]["service_worker"],
            "bg/onyx_compat_worker.js"
        );
        let wrapper = fs::read_to_string(pkg.path().join("bg/onyx_compat_worker.js")).unwrap();
        assert_eq!(
            wrapper,
            "try { importScripts(\"/onyx_compat.js\"); } catch (e) {}\nimportScripts(\"./background.js\");\n"
        );
        let shim = fs::read_to_string(pkg.path().join(SHIM_FILE)).unwrap();
        assert!(shim.contains("var IDENTITY = 'chrome'"));
        assert!(
            shim.contains("'false' === 'true'"),
            "OWNS_CHANNEL must be false"
        );
        assert!(!shim.contains("__ONYX_"));
    }

    #[test]
    fn module_worker_uses_import() {
        let pkg = package(&[("sw.js", "1")]);
        let mut m = json!({"background": {"service_worker": "sw.js", "type": "module"}});
        patch(&mut m, pkg.path());
        let wrapper = fs::read_to_string(pkg.path().join(WORKER_FILE)).unwrap();
        assert_eq!(
            wrapper,
            "import \"/onyx_compat.js\";\nimport \"./sw.js\";\n"
        );
    }

    #[test]
    fn content_scripts_get_shim_first_except_main_world() {
        let pkg = package(&[]);
        let mut m = json!({"content_scripts": [
            {"js": ["a.js"]},
            {"js": ["b.js"], "world": "MAIN"}
        ]});
        assert!(patch(&mut m, pkg.path()));
        assert_eq!(m["content_scripts"][0]["js"], json!([SHIM_FILE, "a.js"]));
        assert_eq!(m["content_scripts"][1]["js"], json!(["b.js"]));
    }

    #[test]
    fn page_tag_after_head() {
        let out =
            page_with_shim("<!DOCTYPE html><html><HEAD lang=x><title>t</title>", false).unwrap();
        assert_eq!(
            out,
            "<!DOCTYPE html><html><HEAD lang=x><script src=\"/onyx_compat.js\"></script><title>t</title>"
        );
        // `<header>` is not a head tag; `<html>` is the next best.
        let out = page_with_shim("<html><body><header>x</header>", false).unwrap();
        assert!(out.starts_with("<html><script"));
    }

    #[test]
    fn fragment_untouched_unless_named() {
        assert_eq!(page_with_shim("<div>x</div>", false), None);
        assert!(
            page_with_shim("<div>x</div>", true)
                .unwrap()
                .starts_with("<script")
        );
        let pkg = package(&[
            ("popup.html", "<div>p</div>"),
            ("frag.html", "<div>f</div>"),
        ]);
        let mut m = json!({"action": {"default_popup": "./popup.html?x=1"}});
        patch(&mut m, pkg.path());
        assert!(
            fs::read_to_string(pkg.path().join("popup.html"))
                .unwrap()
                .contains(SHIM_FILE)
        );
        assert_eq!(
            fs::read_to_string(pkg.path().join("frag.html")).unwrap(),
            "<div>f</div>"
        );
    }

    #[test]
    fn patch_is_idempotent() {
        let pkg = package(&[
            ("bg.js", "1"),
            ("empty.js", "  \n"),
            ("index.html", "<html><head></head></html>"),
        ]);
        let mut m =
            json!({"background": {"scripts": ["bg.js"]}, "content_scripts": [{"js": ["c.js"]}]});
        assert!(patch(&mut m, pkg.path()));
        let snapshot = |p: &Path| {
            let mut v: Vec<_> = package_files(p)
                .into_iter()
                .map(|(f, r)| (r, fs::read(f).unwrap()))
                .collect();
            v.sort();
            v
        };
        let before = (m.clone(), snapshot(pkg.path()));
        assert!(!patch(&mut m, pkg.path()));
        assert_eq!((m, snapshot(pkg.path())), before);
        let state = fs::read_to_string(pkg.path().join(STATE_FILE)).unwrap();
        assert_eq!(state, r#"{"emptyScripts":["empty.js"]}"#);
    }

    #[test]
    fn never_writes_through_parent_dir() {
        let outer = tempfile::tempdir().unwrap();
        let root = outer.path().join("pkg");
        fs::create_dir(&root).unwrap();
        fs::write(root.join("x.js"), "1").unwrap();
        let mut m = json!({"background": {"service_worker": "../x.js"}});
        patch(&mut m, &root);
        assert!(!outer.path().join(WORKER_FILE).exists());
        assert_eq!(m["background"]["service_worker"], "../x.js");
        // A symlinked folder that leads out of the package is refused too.
        std::os::unix::fs::symlink(outer.path(), root.join("out")).unwrap();
        let mut m = json!({"background": {"service_worker": "out/y.js"}});
        patch(&mut m, &root);
        assert!(!outer.path().join(WORKER_FILE).exists());
    }
}
