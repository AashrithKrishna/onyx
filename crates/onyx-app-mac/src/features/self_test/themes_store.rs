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

type Starter = (&'static str, &'static str, &'static str, String, &'static [&'static str], SpaceTheme);

/// Themes based on open-source colour schemes: id, name, project, licence, description, tags, dots, scheme.
/// Dots are the scheme's own background shades (no pink); see the project credits in `notices-extra.md`.
#[allow(clippy::type_complexity)]
const PORTS: &[(&str, &str, &str, &str, &str, &[&str], [(&str, f64, f64); 3], Scheme)] = &[
    ("catppuccin-latte", "Catppuccin Latte", "Catppuccin", "MIT", "Soft cool greys with a warm, creamy feel. Gentle on bright days.", &["light", "cool", "minimal"], [("#eff1f5", 0.5, 0.5), ("#e6e9ef", 0.4, 0.6), ("#dce0e8", 0.3, 0.7)], Scheme::Light),
    ("catppuccin-frappe", "Catppuccin Frappé", "Catppuccin", "MIT", "Muted blue-grey with a calm, low-contrast feel.", &["dark", "cool", "minimal"], [("#414559", 0.5, 0.5), ("#303446", 0.4, 0.6), ("#232634", 0.3, 0.7)], Scheme::Dark),
    ("catppuccin-macchiato", "Catppuccin Macchiato", "Catppuccin", "MIT", "Deep slate blue. Cosy and easy on the eyes.", &["dark", "cool"], [("#363a4f", 0.5, 0.5), ("#24273a", 0.4, 0.6), ("#181926", 0.3, 0.7)], Scheme::Dark),
    ("catppuccin-mocha", "Catppuccin Mocha", "Catppuccin", "MIT", "The darkest Catppuccin: rich indigo-black for late evenings.", &["dark", "cool"], [("#313244", 0.5, 0.5), ("#1e1e2e", 0.4, 0.6), ("#11111b", 0.3, 0.7)], Scheme::Dark),
    ("rose-pine", "Rosé Pine", "Rosé Pine", "MIT", "Dusky purple-black, quiet and classy.", &["dark", "cool", "minimal"], [("#26233a", 0.5, 0.5), ("#1f1d2e", 0.4, 0.6), ("#191724", 0.3, 0.7)], Scheme::Dark),
    ("rose-pine-moon", "Rosé Pine Moon", "Rosé Pine", "MIT", "A lighter, moonlit violet-grey take on Rosé Pine.", &["dark", "cool"], [("#393552", 0.5, 0.5), ("#2a273f", 0.4, 0.6), ("#232136", 0.3, 0.7)], Scheme::Dark),
    ("rose-pine-dawn", "Rosé Pine Dawn", "Rosé Pine", "MIT", "Warm cream and soft sand for slow mornings.", &["light", "warm", "minimal"], [("#fffaf3", 0.5, 0.5), ("#faf4ed", 0.4, 0.6), ("#f2e9e1", 0.3, 0.7)], Scheme::Light),
    ("tokyo-night", "Tokyo Night", "Tokyo Night", "Apache-2.0", "Deep night blue with a cool, city-lights calm.", &["dark", "cool"], [("#292e42", 0.5, 0.5), ("#1a1b26", 0.4, 0.6), ("#16161e", 0.3, 0.7)], Scheme::Dark),
    ("tokyo-night-storm", "Tokyo Night Storm", "Tokyo Night", "Apache-2.0", "A slightly lighter, stormy blue-grey Tokyo Night.", &["dark", "cool"], [("#292e42", 0.5, 0.5), ("#24283b", 0.4, 0.6), ("#1f2335", 0.3, 0.7)], Scheme::Dark),
    ("tokyo-night-day", "Tokyo Night Day", "Tokyo Night", "Apache-2.0", "Pale blue-grey daylight. Clean and cool.", &["light", "cool", "minimal"], [("#e1e2e7", 0.5, 0.5), ("#d0d5e3", 0.4, 0.6), ("#c1c9df", 0.3, 0.7)], Scheme::Light),
    ("kanagawa-wave", "Kanagawa Wave", "Kanagawa", "MIT", "Ink-dark with a hint of wave blue, inspired by Japanese woodblock prints.", &["dark", "cool"], [("#223249", 0.5, 0.5), ("#1f1f28", 0.4, 0.6), ("#16161d", 0.3, 0.7)], Scheme::Dark),
    ("kanagawa-dragon", "Kanagawa Dragon", "Kanagawa", "MIT", "Warm charcoal and soot. Dark and grounded.", &["dark", "warm", "minimal"], [("#282727", 0.5, 0.5), ("#181616", 0.4, 0.6), ("#0d0c0c", 0.3, 0.7)], Scheme::Dark),
    ("kanagawa-lotus", "Kanagawa Lotus", "Kanagawa", "MIT", "Pale parchment yellow for soft, paper-like reading.", &["light", "warm"], [("#f2ecbc", 0.5, 0.5), ("#e5ddb0", 0.4, 0.6), ("#dcd5ac", 0.3, 0.7)], Scheme::Light),
    ("ayu-dark", "Ayu Dark", "Ayu", "MIT", "Near-black with a faint blue tint. Crisp and focused.", &["dark", "cool", "minimal"], [("#161a24", 0.5, 0.5), ("#10141c", 0.4, 0.6), ("#0d1017", 0.3, 0.7)], Scheme::Dark),
    ("ayu-mirage", "Ayu Mirage", "Ayu", "MIT", "Soft dusk blue-grey, easier than pure dark.", &["dark", "cool"], [("#242936", 0.5, 0.5), ("#1f2430", 0.4, 0.6), ("#181c26", 0.3, 0.7)], Scheme::Dark),
    ("ayu-light", "Ayu Light", "Ayu", "MIT", "Bright, neutral white with cool grey shadows.", &["light", "minimal"], [("#fcfcfc", 0.5, 0.5), ("#f8f9fa", 0.4, 0.6), ("#ebeef0", 0.3, 0.7)], Scheme::Light),
    ("dracula", "Dracula", "Dracula", "MIT", "Classic dark blue-grey with a slight violet cast.", &["dark", "cool"], [("#343746", 0.5, 0.5), ("#282a36", 0.4, 0.6), ("#21222c", 0.3, 0.7)], Scheme::Dark),
    ("alucard", "Alucard", "Dracula", "MIT", "Dracula's light sibling: warm cream with soft grey shadows.", &["light", "warm", "minimal"], [("#fffbeb", 0.5, 0.5), ("#ece9df", 0.4, 0.6), ("#dedccf", 0.3, 0.7)], Scheme::Light),
    ("nord", "Nord", "Nord", "MIT", "Polar Night: arctic blue-grey, calm and understated.", &["dark", "cool", "minimal"], [("#434c5e", 0.5, 0.5), ("#3b4252", 0.4, 0.6), ("#2e3440", 0.3, 0.7)], Scheme::Dark),
    ("nord-light", "Nord Snow Storm", "Nord", "MIT", "Snow Storm: crisp, cool whites with a hint of ice.", &["light", "cool", "minimal"], [("#eceff4", 0.5, 0.5), ("#e5e9f0", 0.4, 0.6), ("#d8dee9", 0.3, 0.7)], Scheme::Light),
    ("gruvbox-dark", "Gruvbox Dark", "Gruvbox", "MIT", "Warm, earthy charcoal with a retro feel.", &["dark", "warm"], [("#3c3836", 0.5, 0.5), ("#282828", 0.4, 0.6), ("#1d2021", 0.3, 0.7)], Scheme::Dark),
    ("gruvbox-light", "Gruvbox Light", "Gruvbox", "MIT", "Warm parchment with soft tan shadows.", &["light", "warm"], [("#fbf1c7", 0.5, 0.5), ("#f2e5bc", 0.4, 0.6), ("#ebdbb2", 0.3, 0.7)], Scheme::Light),
    ("everforest-dark", "Everforest Dark", "Everforest", "MIT", "Soft forest greys with a green-blue tint.", &["dark", "cool"], [("#384b55", 0.5, 0.5), ("#2d353b", 0.4, 0.6), ("#232a2e", 0.3, 0.7)], Scheme::Dark),
    ("everforest-light", "Everforest Light", "Everforest", "MIT", "Warm paper cream with gentle sage shadows.", &["light", "warm", "minimal"], [("#fdf6e3", 0.5, 0.5), ("#f4f0d9", 0.4, 0.6), ("#efebd4", 0.3, 0.7)], Scheme::Light),
    ("solarized-dark", "Solarized Dark", "Solarized", "MIT", "Deep teal-black, the precision-tuned classic.", &["dark", "cool"], [("#073642", 0.5, 0.5), ("#002b36", 0.4, 0.6), ("#002b36", 0.3, 0.7)], Scheme::Dark),
    ("solarized-light", "Solarized Light", "Solarized", "MIT", "Warm cream and sand, tuned for low glare.", &["light", "warm", "minimal"], [("#fdf6e3", 0.5, 0.5), ("#eee8d5", 0.4, 0.6), ("#eee8d5", 0.3, 0.7)], Scheme::Light),
    ("one-dark", "One Dark", "Atom One", "MIT", "Atom's familiar blue-grey dark theme.", &["dark", "cool", "minimal"], [("#353b45", 0.5, 0.5), ("#282c34", 0.4, 0.6), ("#21252b", 0.3, 0.7)], Scheme::Dark),
    ("one-light", "One Light", "Atom One", "MIT", "Atom's clean, near-white light theme.", &["light", "minimal"], [("#fafafa", 0.5, 0.5), ("#eaebeb", 0.4, 0.6), ("#dbdbdc", 0.3, 0.7)], Scheme::Light),
    ("night-owl", "Night Owl", "Night Owl", "MIT", "Deep midnight blue, made for late-night work.", &["dark", "cool"], [("#0b2942", 0.5, 0.5), ("#011627", 0.4, 0.6), ("#01111d", 0.3, 0.7)], Scheme::Dark),
    ("light-owl", "Light Owl", "Night Owl", "MIT", "The daytime Night Owl: soft whites and pale blue-grey.", &["light", "cool", "minimal"], [("#fbfbfb", 0.5, 0.5), ("#f0f0f0", 0.4, 0.6), ("#e0e7ea", 0.3, 0.7)], Scheme::Light),
    ("tomorrow-night", "Tomorrow Night", "Tomorrow", "MIT", "Neutral charcoal greys. Simple and readable.", &["dark", "minimal"], [("#373b41", 0.5, 0.5), ("#282a2e", 0.4, 0.6), ("#1d1f21", 0.3, 0.7)], Scheme::Dark),
    ("tomorrow", "Tomorrow", "Tomorrow", "MIT", "Plain white with light grey shadows.", &["light", "minimal"], [("#ffffff", 0.5, 0.5), ("#efefef", 0.4, 0.6), ("#d6d6d6", 0.3, 0.7)], Scheme::Light),
    ("iceberg-dark", "Iceberg Dark", "Iceberg", "MIT", "Cool, bluish dark with an icy calm.", &["dark", "cool"], [("#272c42", 0.5, 0.5), ("#1e2132", 0.4, 0.6), ("#161821", 0.3, 0.7)], Scheme::Dark),
    ("iceberg-light", "Iceberg Light", "Iceberg", "MIT", "Cool blue-grey light theme, crisp and soft.", &["light", "cool", "minimal"], [("#e8e9ec", 0.5, 0.5), ("#dcdfe7", 0.4, 0.6), ("#cad0de", 0.3, 0.7)], Scheme::Light),
    ("papercolor-dark", "PaperColor Dark", "PaperColor", "MIT", "Neutral dark greys with no tint.", &["dark", "minimal"], [("#3a3a3a", 0.5, 0.5), ("#303030", 0.4, 0.6), ("#1c1c1c", 0.3, 0.7)], Scheme::Dark),
    ("papercolor-light", "PaperColor Light", "PaperColor", "MIT", "Paper-like light greys, clean and quiet.", &["light", "minimal"], [("#eeeeee", 0.5, 0.5), ("#e4e4e4", 0.4, 0.6), ("#d0d0d0", 0.3, 0.7)], Scheme::Light),
    ("edge-dark", "Edge Dark", "Edge", "MIT", "Slate grey with a subtle blue lift.", &["dark", "cool"], [("#354157", 0.5, 0.5), ("#2c2e34", 0.4, 0.6), ("#24262a", 0.3, 0.7)], Scheme::Dark),
    ("edge-light", "Edge Light", "Edge", "MIT", "Bright white with a faint blue tint.", &["light", "cool", "minimal"], [("#fafafa", 0.5, 0.5), ("#eef1f4", 0.4, 0.6), ("#e3eaf6", 0.3, 0.7)], Scheme::Light),
    ("oceanic-next", "Oceanic Next", "Oceanic Next", "MIT", "Deep sea blue-grey, calm and low-contrast.", &["dark", "cool"], [("#343d46", 0.5, 0.5), ("#1b2b34", 0.4, 0.6), ("#1b2b34", 0.3, 0.7)], Scheme::Dark),
    ("sonokai", "Sonokai", "Sonokai", "MIT", "Neutral dark grey, balanced and easy on the eyes.", &["dark", "minimal"], [("#33353f", 0.5, 0.5), ("#2c2e34", 0.4, 0.6), ("#222327", 0.3, 0.7)], Scheme::Dark),
];

/// id, name, author, description, tags, theme.
fn starters() -> Vec<Starter> {
    let ports = PORTS.iter().map(|(id, name, project, licence, desc, tags, dots, scheme)| {
        (*id, *name, *project, format!("{desc} Colours from {project} ({licence} licence)."), *tags, custom(*dots, *scheme))
    });
    onyx_starters().into_iter().map(|(id, name, desc, tags, theme)| (id, name, "Onyx", desc.to_owned(), tags, theme)).chain(ports).collect()
}

/// id, name, description, tags, theme.
fn onyx_starters() -> Vec<(&'static str, &'static str, &'static str, &'static [&'static str], SpaceTheme)> {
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
    for (id, name, author, description, tags, theme) in starters() {
        // The pink rule applies to every dot, hand-picked ones included.
        if let Some(d) = theme.dots.iter().find(|d| presets::is_excluded_hue(d.rgb)) {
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
            author: author.into(),
            description,
            version: "1.0.0".into(),
            min_onyx_version: "1.3.0".into(),
            sha256: sha256_hex(&zip),
            preview: format!("{id}.png"),
            tags: tags.iter().map(|t| (*t).to_owned()).collect(),
            created: if author == "Onyx" { "2026-12-09" } else { "2026-12-10" }.into(),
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
                browse::search_for("meadow");
                let one = cards();
                browse::search_for("");
                let all = cards().len();
                if one.len() != 1 || !one[0].starts_with("Meadow") || all != starters().len() {
                    return Err(format!("search gave {one:?}, then {all}"));
                }
                Ok("one match for meadow, all back after clearing".into())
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
