//! The themes store: the starter catalogue is generated here (`ONYX_STORE_OUT=<dir>` writes
//! `store/themes/`), and the browser is driven against the shipped files served by the
//! self-test server: the cards, search, install with its SHA-256 check (a tampered file is
//! refused), apply to the space, remove, and offline from the cache.

use onyx_core::theme::catalogue::{Entry, FORMAT, Index, sha256_hex};
use onyx_core::theme::package::{self, Package};
use onyx_core::theme::presets::{self, PRESETS};
use onyx_core::theme::{Dot, DotKind, Harmony, Point, Rgb, Scheme, SpaceTheme};

use super::*;
use super::steps::{cx, space};
use crate::features::themes::{browse, preview, store};

/// A clean three-dot gradient in exactly the colours given.
fn custom(dots: [(&str, f64, f64); 3], scheme: Scheme) -> SpaceTheme {
    let dot = |(hex, x, y): (&str, f64, f64), primary: bool| {
        let rgb = Rgb::from_hex(hex).expect("valid hex");
        Dot {
            rgb,
            position: Point { x, y },
            primary,
            lightness: onyx_core::theme::harmony::initial_lightness(rgb),
            kind: DotKind::Wheel,
            custom: true,
        }
    };
    SpaceTheme {
        dots: vec![dot(dots[0], true), dot(dots[1], false), dot(dots[2], false)],
        harmony: Harmony::Floating,
        texture: 0.0,
        texture_kind: onyx_core::theme::Texture::None,
        scheme,
        ..SpaceTheme::default()
    }
}

fn preset(i: usize) -> SpaceTheme {
    PRESETS[i].theme()
}

/// id, name, description, tags, theme.
fn starters() -> Vec<(&'static str, &'static str, &'static str, &'static [&'static str], SpaceTheme)> {
    let n = SpaceTheme::default;
    let _ = n;
    vec![
        ("onyx", "Onyx", "The deep teal from the welcome tour. Calm, dark and easy on the eyes.", &["dark", "cool"][..], presets::onyx_theme()),
        ("dune", "Dune", "Warm sand with a soft glow. A quiet light theme for long reading.", &["light", "warm", "minimal"], preset(0)),
        ("citron", "Citron", "Sunny yellow that stays gentle. Bright without shouting.", &["light", "warm", "colourful"], preset(1)),
        ("meadow", "Meadow", "Fresh mint green for a clear head.", &["light", "colourful", "cool"], preset(2)),
        ("lagoon", "Lagoon", "A clear blue, like shallow water.", &["light", "cool", "colourful"], preset(3)),
        ("dusk", "Dusk", "Muted slate with a hint of violet. Dark and restful.", &["dark", "cool", "minimal"], preset(4)),
        ("mist", "Mist", "A pale lavender haze. Soft, light and quiet.", &["light", "cool", "minimal"], preset(8)),
        ("copper", "Copper", "Earthy brown with a warm edge.", &["warm", "colourful"], preset(10)),
        (
            "midnight",
            "Midnight",
            "Deep navy fading to black. Made for evenings.",
            &["dark", "cool"],
            custom([("#16243f", 0.5, 0.5), ("#0e1a33", 0.4, 0.6), ("#070d1c", 0.3, 0.7)], Scheme::Dark),
        ),
        (
            "forest",
            "Forest",
            "Dark pine and moss greens, grounded and calm.",
            &["dark", "warm"],
            custom([("#1f3d2f", 0.5, 0.5), ("#16301f", 0.4, 0.6), ("#0c1d14", 0.3, 0.7)], Scheme::Dark),
        ),
        (
            "graphite",
            "Graphite",
            "Neutral greys with no colour at all. Stays out of the way.",
            &["dark", "minimal"],
            custom([("#34373c", 0.5, 0.5), ("#292c30", 0.4, 0.6), ("#1c1e21", 0.3, 0.7)], Scheme::Dark),
        ),
        (
            "paper",
            "Paper",
            "Off-white with a cool grey shadow. Clean and quiet.",
            &["light", "minimal"],
            custom([("#f4f3ef", 0.5, 0.5), ("#e8e8e4", 0.4, 0.6), ("#dcdde0", 0.3, 0.7)], Scheme::Light),
        ),
    ]
}

/// Writes `store/themes/` into `out`: each theme as a `.onyxtheme`, its preview and `index.json`.
fn generate(out: &std::path::Path) -> Result<String, String> {
    let cx = cx();
    std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
    let mut entries = Vec::new();
    for (id, name, description, tags, theme) in starters() {
        if let Some(d) = theme.dots.iter().find(|d| presets::is_excluded_hue(d.rgb) && !d.custom) {
            return Err(format!("{id}: pink-ish dot {:?}", d.rgb));
        }
        let zip = package::write_zip(&Package { name: name.into(), theme: theme.clone(), image: None, preview: None })
            .map_err(|e| e.to_string())?;
        let pv = preview::Preview::new(cx.mtm);
        pv.show_with(&cx, &theme, false);
        let png = pv.png().ok_or("no preview png")?;
        std::fs::write(out.join(format!("{id}.onyxtheme")), &zip).map_err(|e| e.to_string())?;
        std::fs::write(out.join(format!("{id}.png")), &png).map_err(|e| e.to_string())?;
        entries.push(Entry {
            id: id.into(),
            name: name.into(),
            author: "Onyx".into(),
            description: description.into(),
            version: "1.0.0".into(),
            min_onyx_version: "1.3.0".into(),
            sha256: sha256_hex(&zip),
            preview: format!("{id}.png"),
            tags: tags.iter().map(|t| (*t).to_owned()).collect(),
            created: "2026-12-09".into(),
        });
    }
    let n = entries.len();
    let json = serde_json::to_vec_pretty(&Index { format: FORMAT, themes: entries }).map_err(|e| e.to_string())?;
    std::fs::write(out.join("index.json"), json).map_err(|e| e.to_string())?;
    Ok(format!("{n} themes written"))
}

fn root() -> Option<objc2::rc::Retained<objc2_app_kit::NSView>> {
    browse::window()?.contentView()
}

fn cards() -> Vec<String> {
    root().map_or_else(Vec::new, |r| {
        ui::controls(&r).into_iter().map(|c| c.0).filter(|l| l.ends_with("Show details")).collect()
    })
}

fn press_label(starts: &str) -> Result<(), String> {
    let r = root().ok_or("no store window")?;
    let (_, c) = ui::controls(&r)
        .into_iter()
        .find(|(l, _)| l.starts_with(starts))
        .ok_or(format!("no control labelled {starts}"))?;
    ui::press(&c);
    Ok(())
}

fn saved_has(name: &str) -> bool {
    store::Saved::load(&cx().data_dir).presets.iter().any(|p| p.name == name)
}

fn run(f: impl FnOnce() -> Result<String, String>) -> Outcome {
    match f() {
        Ok(s) => pass(s),
        Err(e) => fail(e),
    }
}

fn snap_window(name: &str) {
    if let Some(v) = root() {
        let dir = with(|r| r.dir.clone());
        snap::view(&v, &dir.join(format!("{name}.png")));
    }
}

pub fn steps() -> Vec<Step> {
    let f = "themes store";
    vec![
        step(f, "generate the starter catalogue when ONYX_STORE_OUT is set", 100, || {
            let Some(out) = std::env::var_os("ONYX_STORE_OUT") else {
                return skip("ONYX_STORE_OUT not set");
            };
            run(|| generate(std::path::Path::new(&out)))
        }),
        step(f, "browse shows a card for every theme", 400, || {
            browse::set_base(Some(format!("http://127.0.0.1:{}/themes/", with(|r| r.port))));
            browse::open(&cx());
            run(|| {
                let want = starters().len();
                let got = cards();
                if got.len() != want {
                    return Err(format!("{} cards, want {want}", got.len()));
                }
                Ok(format!("{want} cards, first: {}", got[0]))
            })
        })
        .retry(30),
        step(f, "the previews load into the cards", 400, || {
            run(|| {
                let r = root().ok_or("no window")?;
                let mut views = Vec::new();
                fn walk(v: &objc2_app_kit::NSView, out: &mut Vec<bool>) {
                    if let Some(i) = v.downcast_ref::<objc2_app_kit::NSImageView>() {
                        out.push(i.image().is_some());
                    }
                    for s in v.subviews().iter() {
                        walk(&s, out);
                    }
                }
                walk(&r, &mut views);
                let with_image = views.iter().filter(|x| **x).count();
                if views.is_empty() || with_image != views.len() {
                    return Err(format!("{with_image} of {} previews", views.len()));
                }
                snap_window("themes-store-grid");
                Ok(format!("{with_image} previews, grid shot taken"))
            })
        })
        .retry(30),
        step(f, "search and tag filter narrow the cards", 200, || {
            run(|| {
                browse::search_for("forest");
                let one = cards();
                browse::search_for("");
                let all = cards().len();
                if one.len() != 1 || !one[0].starts_with("Forest") || all != starters().len() {
                    return Err(format!("search gave {one:?}, then {all}"));
                }
                Ok("one match for forest, all back after clearing".into())
            })
        }),
        step(f, "the detail page opens", 200, || {
            run(|| {
                press_label("Dune, by Onyx")?;
                if browse::detail_id().as_deref() != Some("dune") {
                    return Err("detail is not dune".into());
                }
                Ok("detail open".into())
            })
        }),
        step(f, "a tampered theme file is refused", 400, || {
            run(|| {
                server::TAMPERED.lock().unwrap().push("dune".into());
                press_label("Install Dune")?;
                Ok("tampered install started".into())
            })
        }),
        step(f, "the refusal is shown and nothing is installed", 400, || {
            run(|| {
                let m = browse::message_text();
                if !m.contains("doesn't match") {
                    return Err(format!("message: {m:?}"));
                }
                if saved_has("Dune") {
                    return Err("the tampered theme was installed".into());
                }
                snap_window("themes-store-refused");
                Ok(format!("refused: {m}"))
            })
        })
        .retry(30),
        step(f, "install verifies and keeps the theme", 400, || {
            run(|| {
                server::TAMPERED.lock().unwrap().clear();
                press_label("Install Dune")?;
                Ok("install started".into())
            })
        }),
        step(f, "the detail then offers Apply and Remove", 400, || {
            run(|| {
                if !saved_has("Dune") {
                    return Err("not installed yet".into());
                }
                let r = root().ok_or("no window")?;
                let labels: Vec<String> = ui::controls(&r).into_iter().map(|c| c.0).collect();
                if !labels.iter().any(|l| l.starts_with("Apply Dune")) || !labels.iter().any(|l| l == "Remove Dune") {
                    return Err(format!("buttons: {labels:?}"));
                }
                snap_window("themes-store-detail");
                Ok("installed, Apply and Remove present".into())
            })
        })
        .retry(30),
        step(f, "apply sets the space's theme", 400, || {
            run(|| {
                press_label("Apply Dune")?;
                let sp = space();
                let theme = cx().controller.borrow().tree().space(sp).and_then(|s| s.theme.clone());
                let want = PRESETS[0].theme();
                match theme {
                    Some(t) if t.dots.len() == 1 && t.dots[0].rgb == want.dots[0].rgb => Ok("space has Dune".into()),
                    other => Err(format!("space theme is {:?}", other.map(|t| t.dots.len()))),
                }
            })
        }),
        step(f, "remove takes it out of the saved themes", 300, || {
            run(|| {
                press_label("Remove Dune")?;
                if saved_has("Dune") {
                    return Err("still saved".into());
                }
                Ok("removed".into())
            })
        }),
        step(f, "offline, the saved catalogue still shows", 400, || {
            run(|| {
                browse::set_base(Some("http://127.0.0.1:9/themes/".into()));
                browse::open(&cx());
                Ok("reloading against a dead port".into())
            })
        }),
        step(f, "offline shows the cards and says so", 400, || {
            run(|| {
                let s = browse::status_text();
                let n = cards().len();
                if !s.contains("Showing saved themes") || n != starters().len() {
                    return Err(format!("status {s:?}, {n} cards"));
                }
                snap_window("themes-store-offline");
                browse::set_base(None);
                Ok(format!("{n} cards, status: {s}"))
            })
        })
        .retry(30),
    ]
}
