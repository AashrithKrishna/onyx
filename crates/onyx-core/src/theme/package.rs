//! The `.onyxtheme` format: a folder or a zip holding `theme.json`, an optional background
//! image and an optional `preview.png`. Everything read here is untrusted: size caps, PNG/JPEG/
//! HEIC only (checked by content, not extension), no paths from the archive ever touch the disk,
//! no URLs, unknown fields ignored, and every error carries a line and column.

use std::io::{Read, Write};
use std::path::Path;

use serde_json::{Map, Value};

use super::overrides::{
    BLUR_MAX, DIM_MAX, RADIUS_MAX, ROW_HEIGHT_MAX, ROW_HEIGHT_MIN, safe_file_name,
};
use super::{Rgb, SpaceTheme};

/// The newest `version` this build reads and writes.
pub const VERSION: u32 = 1;
/// Everything in a package, uncompressed, and the archive itself.
pub const MAX_TOTAL: u64 = 10 * 1024 * 1024;
pub const MAX_JSON: u64 = 256 * 1024;
pub const MAX_IMAGE_SIDE: u32 = 4096;
const MAX_ENTRIES: usize = 32;
pub const THEME_JSON: &str = "theme.json";
pub const PREVIEW: &str = "preview.png";
/// Where editors find the schema (the app also ships the file in its bundle).
pub const SCHEMA_REF: &str = "onyxtheme.schema.json";

/// A problem with a theme file, at a place in `theme.json` when it has one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub line: usize,
    pub column: usize,
    pub message: String,
}

impl Problem {
    fn at(line: usize, column: usize, message: impl Into<String>) -> Problem {
        Problem {
            line,
            column,
            message: message.into(),
        }
    }
    fn plain(message: impl Into<String>) -> Problem {
        Problem::at(0, 0, message)
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.line > 0 {
            write!(
                f,
                "Line {}, column {}: {}",
                self.line, self.column, self.message
            )
        } else {
            f.write_str(&self.message)
        }
    }
}

/// A theme with its image bytes.
#[derive(Clone, Debug, PartialEq)]
pub struct Package {
    pub name: String,
    /// `overrides.background.image` is the image's file name inside the package.
    pub theme: SpaceTheme,
    pub image: Option<Vec<u8>>,
    pub preview: Option<Vec<u8>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageKind {
    Png,
    Jpeg,
    Heic,
}

/// The format and pixel size of an image, from its bytes alone.
pub fn sniff_image(b: &[u8]) -> Result<(ImageKind, u32, u32), String> {
    let be = |i: usize| u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    if b.len() >= 24 && b.starts_with(b"\x89PNG\r\n\x1a\n") && &b[12..16] == b"IHDR" {
        return Ok((ImageKind::Png, be(16), be(20)));
    }
    if b.starts_with(&[0xFF, 0xD8]) {
        let mut i = 2;
        while i + 9 < b.len() {
            if b[i] != 0xFF {
                i += 1;
                continue;
            }
            let m = b[i + 1];
            if m == 0xFF {
                i += 1;
                continue;
            }
            if (0xC0..=0xCF).contains(&m) && !matches!(m, 0xC4 | 0xC8 | 0xCC) {
                let h = u32::from(u16::from_be_bytes([b[i + 5], b[i + 6]]));
                let w = u32::from(u16::from_be_bytes([b[i + 7], b[i + 8]]));
                return Ok((ImageKind::Jpeg, w, h));
            }
            if (0xD0..=0xD9).contains(&m) || m == 0x01 {
                i += 2;
                continue;
            }
            let len = usize::from(u16::from_be_bytes([b[i + 2], b[i + 3]]));
            i += 2 + len.max(2);
        }
        return Err("This JPEG has no readable size.".into());
    }
    if b.len() >= 16
        && &b[4..8] == b"ftyp"
        && [&b"heic"[..], b"heix", b"mif1", b"hevc", b"msf1"].contains(&&b[8..12])
    {
        // Every image item (the primary, thumbnails, tiles) declares its size in an `ispe`
        // box, so the largest of them bounds the primary image whatever order they come in.
        let scope = heic_meta(b).unwrap_or(b);
        let (mut w, mut h, mut any) = (0, 0, false);
        for (p, _) in scope.windows(4).enumerate().filter(|(_, x)| *x == b"ispe") {
            if p + 16 <= scope.len() {
                let at = |i: usize| {
                    u32::from_be_bytes([scope[i], scope[i + 1], scope[i + 2], scope[i + 3]])
                };
                (w, h, any) = (w.max(at(p + 8)), h.max(at(p + 12)), true);
            }
        }
        if any {
            return Ok((ImageKind::Heic, w, h));
        }
        return Err("This HEIC image has no readable size.".into());
    }
    Err("Background images must be PNG, JPEG or HEIC.".into())
}

/// The bytes of the top-level `meta` box (where the image items and their sizes are listed).
fn heic_meta(b: &[u8]) -> Option<&[u8]> {
    let mut i = 0;
    while i + 8 <= b.len() {
        let size = u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as usize;
        let end = match size {
            0 => b.len(),
            1 => return None, // a 64-bit box size: not worth following here
            n => i.checked_add(n)?.min(b.len()),
        };
        if &b[i + 4..i + 8] == b"meta" {
            return Some(&b[i + 8..end]);
        }
        if end <= i {
            return None;
        }
        i = end;
    }
    None
}

fn check_image(bytes: &[u8]) -> Result<ImageKind, Problem> {
    let (kind, w, h) = sniff_image(bytes).map_err(Problem::plain)?;
    if w == 0 || h == 0 || w > MAX_IMAGE_SIDE || h > MAX_IMAGE_SIDE {
        return Err(Problem::plain(format!(
            "The background image is {w} by {h} pixels; the most is {MAX_IMAGE_SIDE}."
        )));
    }
    Ok(kind)
}

// MARK: - theme.json

/// Line and column (1-based) of the first `"key"` used as a key in `text`.
fn locate(text: &str, key: &str) -> (usize, usize) {
    let needle = format!("\"{key}\"");
    let mut from = 0;
    while let Some(p) = text[from..].find(&needle) {
        let at = from + p;
        if text[at + needle.len()..].trim_start().starts_with(':') {
            let before = &text[..at];
            let line = before.matches('\n').count() + 1;
            let col = before.rsplit('\n').next().map_or(0, |l| l.chars().count()) + 1;
            return (line, col);
        }
        from = at + needle.len();
    }
    (1, 1)
}

struct Check<'a> {
    text: &'a str,
    out: Vec<Problem>,
}

impl Check<'_> {
    fn bad(&mut self, key: &str, message: impl Into<String>) {
        let (l, c) = locate(self.text, key);
        self.out.push(Problem::at(l, c, message));
    }

    fn colour(&mut self, o: &Map<String, Value>, key: &str) {
        if let Some(v) = o.get(key).filter(|v| !v.is_null())
            && !v.as_str().is_some_and(|s| {
                s.trim_start().starts_with('#') && Rgb::from_hex(s.trim()).is_some()
            })
        {
            self.bad(key, format!("\"{key}\" must be a colour like \"#2a9d8f\"."));
        }
    }

    fn number(&mut self, o: &Map<String, Value>, key: &str, lo: f64, hi: f64) {
        if let Some(v) = o.get(key).filter(|v| !v.is_null()) {
            match v.as_f64() {
                Some(x) if x.is_finite() && (lo..=hi).contains(&x) => {}
                Some(_) => self.bad(key, format!("\"{key}\" must be between {lo} and {hi}.")),
                None => self.bad(key, format!("\"{key}\" must be a number.")),
            }
        }
    }

    fn one_of(&mut self, o: &Map<String, Value>, key: &str, allowed: &[&str]) {
        if let Some(v) = o.get(key).filter(|v| !v.is_null())
            && !v.as_str().is_some_and(|s| allowed.contains(&s))
        {
            self.bad(
                key,
                format!("\"{key}\" must be one of: {}.", allowed.join(", ")),
            );
        }
    }
}

/// Strictly checks a `theme.json` text and reads it. Unknown fields are ignored; every wrong
/// type or out-of-range value is reported with its line and column.
pub fn parse_theme_json(text: &str) -> Result<(String, SpaceTheme), Vec<Problem>> {
    if text.len() as u64 > MAX_JSON {
        return Err(vec![Problem::plain("theme.json is too large.")]);
    }
    let value: Value = serde_json::from_str(text)
        .map_err(|e| vec![Problem::at(e.line(), e.column(), e.to_string())])?;
    let Some(o) = value.as_object() else {
        return Err(vec![Problem::at(1, 1, "theme.json must be an object.")]);
    };
    let mut c = Check {
        text,
        out: Vec::new(),
    };
    match o.get("version").and_then(Value::as_u64) {
        None => c.bad(
            "version",
            "\"version\" must be a whole number, currently 1.",
        ),
        Some(0) => c.bad("version", "\"version\" starts at 1."),
        Some(v) if v > u64::from(VERSION) => {
            c.bad("version", "This theme was made by a newer version of Onyx.");
        }
        _ => {}
    }
    if let Some(n) = o.get("name").filter(|v| !v.is_null())
        && !n.as_str().is_some_and(|s| s.chars().count() <= 80)
    {
        c.bad("name", "\"name\" must be text of at most 80 characters.");
    }
    for k in [
        "accent",
        "sidebarTint",
        "textPrimary",
        "textSecondary",
        "selectedRow",
        "hoverRow",
    ] {
        c.colour(o, k);
    }
    c.number(o, "sidebarOpacity", 0.0, 1.0);
    c.number(o, "cornerRadius", 0.0, RADIUS_MAX);
    c.number(o, "rowHeight", ROW_HEIGHT_MIN, ROW_HEIGHT_MAX);
    c.number(o, "opacity", 0.0, 1.0);
    c.number(o, "texture", 0.0, 1.0);
    c.one_of(o, "density", &["compact", "comfortable", "spacious"]);
    c.one_of(o, "scheme", &["auto", "light", "dark"]);
    c.one_of(
        o,
        "textureType",
        &["none", "grain", "sand", "denim", "tweed"],
    );
    c.one_of(
        o,
        "harmony",
        &[
            "complementary",
            "singleAnalogous",
            "splitComplementary",
            "analogous",
            "triadic",
            "floating",
        ],
    );
    if let Some(f) = o.get("font").filter(|v| !v.is_null()) {
        match f.as_str() {
            Some(s)
                if s.chars().count() <= 64
                    && !s.contains("://")
                    && !s.chars().any(char::is_control) => {}
            _ => c.bad("font", "\"font\" must be a font family name."),
        }
    }
    if let Some(g) = o.get("gradientColors").filter(|v| !v.is_null())
        && !g.is_array()
    {
        c.bad("gradientColors", "\"gradientColors\" must be a list.");
    }
    if let Some(b) = o.get("background").filter(|v| !v.is_null()) {
        match b.as_object() {
            None => c.bad("background", "\"background\" must be an object."),
            Some(b) => {
                match b.get("image").and_then(Value::as_str) {
                    Some(s) if safe_file_name(s) => {}
                    Some(s) if s.contains(':') => {
                        c.bad(
                            "image",
                            "The background image must be a file in the theme, not a web address.",
                        );
                    }
                    _ => c.bad(
                        "image",
                        "\"image\" must be a plain file name ending in .png, .jpg or .heic.",
                    ),
                }
                c.one_of(b, "fit", &["cover", "contain", "stretch", "center"]);
                c.number(b, "blur", 0.0, BLUR_MAX);
                c.number(b, "dim", 0.0, DIM_MAX);
            }
        }
    }
    if !c.out.is_empty() {
        c.out.sort_by_key(|p| (p.line, p.column));
        return Err(c.out);
    }
    let name = o
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let theme: SpaceTheme = serde_json::from_value(value.clone())
        .map_err(|e| vec![Problem::at(1, 1, e.to_string())])?;
    Ok((name, theme))
}

/// `theme.json` text for a package.
pub fn theme_json(name: &str, theme: &SpaceTheme) -> String {
    let mut v = serde_json::to_value(theme).unwrap_or(Value::Null);
    if let Some(o) = v.as_object_mut() {
        let mut head = Map::new();
        head.insert("$schema".into(), SCHEMA_REF.into());
        head.insert("version".into(), VERSION.into());
        head.insert("name".into(), name.into());
        head.extend(std::mem::take(o));
        *o = head;
    }
    serde_json::to_string_pretty(&v).unwrap_or_default() + "\n"
}

fn finish(
    text: &str,
    image: Option<Vec<u8>>,
    preview: Option<Vec<u8>>,
) -> Result<Package, Vec<Problem>> {
    let (name, mut theme) = parse_theme_json(text)?;
    if let Some(img) = &image {
        check_image(img).map_err(|p| vec![p])?;
    }
    if let Some(p) = &preview
        && !matches!(sniff_image(p), Ok((ImageKind::Png, ..)))
    {
        return Err(vec![Problem::plain("preview.png is not a PNG.")]);
    }
    if image.is_none() {
        // The named image is missing: keep the rest of the theme.
        theme.overrides.background = None;
    }
    Ok(Package {
        name,
        theme,
        image,
        preview,
    })
}

// MARK: - Folder

fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>, Problem> {
    let f = std::fs::File::open(path)
        .map_err(|e| Problem::plain(format!("Couldn't read {}: {e}", path.display())))?;
    let mut b = Vec::new();
    f.take(limit + 1)
        .read_to_end(&mut b)
        .map_err(|e| Problem::plain(e.to_string()))?;
    if b.len() as u64 > limit {
        return Err(Problem::plain(format!("{} is too large.", path.display())));
    }
    Ok(b)
}

/// Reads a theme folder (or a bare `theme.json`). Only the named files are opened, and only if
/// they are plain files (a symlink is never followed).
pub fn read_folder(dir: &Path) -> Result<Package, Vec<Problem>> {
    let (root, json_path) = if dir.is_file() {
        (
            dir.parent().unwrap_or(Path::new(".")).to_path_buf(),
            dir.to_path_buf(),
        )
    } else {
        (dir.to_path_buf(), dir.join(THEME_JSON))
    };
    let plain = |p: &Path| std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_file());
    if !plain(&json_path) {
        return Err(vec![Problem::plain("This folder has no theme.json.")]);
    }
    let text = String::from_utf8(read_limited(&json_path, MAX_JSON).map_err(|p| vec![p])?)
        .map_err(|_| vec![Problem::plain("theme.json is not UTF-8 text.")])?;
    let (_, theme) = parse_theme_json(&text)?;
    let mut total = text.len() as u64;
    let image = match &theme.overrides.background {
        Some(b) if plain(&root.join(&b.image)) => {
            let bytes = read_limited(&root.join(&b.image), MAX_TOTAL).map_err(|e| vec![e])?;
            total += bytes.len() as u64;
            Some(bytes)
        }
        _ => None,
    };
    let pv = root.join(PREVIEW);
    let preview = if plain(&pv) {
        read_limited(&pv, MAX_TOTAL).ok()
    } else {
        None
    };
    total += preview.as_ref().map_or(0, |p| p.len() as u64);
    if total > MAX_TOTAL {
        return Err(vec![Problem::plain("This theme is larger than 10 MB.")]);
    }
    finish(&text, image, preview)
}

/// Writes a package as a folder (created if needed).
pub fn write_folder(pkg: &Package, dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join(THEME_JSON), theme_json(&pkg.name, &pkg.theme))?;
    if let (Some(b), Some(img)) = (&pkg.theme.overrides.background, &pkg.image) {
        std::fs::write(dir.join(&b.image), img)?;
    }
    if let Some(p) = &pkg.preview {
        std::fs::write(dir.join(PREVIEW), p)?;
    }
    Ok(())
}

// MARK: - Zip

/// An entry name that is safe to even consider: relative, no `..`, no backslashes.
fn entry_ok(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('/')
        && !name.contains('\\')
        && !name.contains('\0')
        && !name.split('/').any(|p| p == "..")
}

/// The one top-level folder every entry sits in (what Finder's Compress makes), with a trailing
/// slash; `__MACOSX/` metadata doesn't count. `None` for a flat zip.
fn shared_root<'a>(names: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut root: Option<&str> = None;
    for name in names.filter(|n| !n.starts_with("__MACOSX/")) {
        let (first, _) = name.split_once('/')?;
        if first.is_empty() || root.is_some_and(|r| r != first) {
            return None;
        }
        // A bare file at the top level (no '/') returns None above: not a wrapped theme.
        root = Some(first);
    }
    root.map(|r| format!("{r}/"))
}

/// Reads a zipped theme from memory. Nothing is extracted to disk, so a hostile entry name can
/// only make the import fail.
pub fn read_zip(bytes: &[u8]) -> Result<Package, Vec<Problem>> {
    let bad = |m: &str| vec![Problem::plain(m)];
    if bytes.len() as u64 > MAX_TOTAL {
        return Err(bad("This theme is larger than 10 MB."));
    }
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .map_err(|_| bad("This file is not a theme."))?;
    if zip.len() > MAX_ENTRIES {
        return Err(bad("This theme has too many files."));
    }
    // A name that can't be read fails the loop below.
    let names: Vec<String> = zip
        .file_names()
        .filter_map(|n| n.ok().map(std::borrow::Cow::into_owned))
        .collect();
    let root = shared_root(names.iter().map(String::as_str));
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut total = 0u64;
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|_| bad("This theme is damaged."))?;
        let name = f
            .name()
            .map_err(|_| bad("This theme has a file with an unsafe name."))?
            .into_owned();
        if !entry_ok(&name) {
            return Err(bad("This theme has a file with an unsafe name."));
        }
        if f.is_dir() || f.is_symlink() || name.starts_with("__MACOSX/") {
            continue;
        }
        let name = root
            .as_deref()
            .and_then(|r| name.strip_prefix(r))
            .map_or(name.as_str(), |n| n)
            .to_owned();
        // Only the files the format names are read; anything else is ignored.
        if !(name == THEME_JSON || name == PREVIEW || safe_file_name(&name)) {
            continue;
        }
        let limit = if name == THEME_JSON {
            MAX_JSON
        } else {
            MAX_TOTAL
        };
        let mut data = Vec::new();
        // Read by what actually comes out, not by the size the entry claims.
        (&mut f)
            .take(limit + 1)
            .read_to_end(&mut data)
            .map_err(|_| bad("This theme is damaged."))?;
        total += data.len() as u64;
        if data.len() as u64 > limit || total > MAX_TOTAL {
            return Err(bad("This theme is larger than 10 MB."));
        }
        files.push((name, data));
    }
    let take = |n: &str| files.iter().find(|(f, _)| f == n).map(|(_, d)| d.clone());
    let json = take(THEME_JSON).ok_or_else(|| bad("This theme has no theme.json."))?;
    let text = String::from_utf8(json).map_err(|_| bad("theme.json is not UTF-8 text."))?;
    let (_, theme) = parse_theme_json(&text)?;
    let image = theme
        .overrides
        .background
        .as_ref()
        .and_then(|b| take(&b.image));
    finish(&text, image, take(PREVIEW))
}

pub fn write_zip(pkg: &Package) -> std::io::Result<Vec<u8>> {
    let mut out = std::io::Cursor::new(Vec::new());
    let mut z = zip::ZipWriter::new(&mut out);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let io = |e: zip::result::ZipError| std::io::Error::other(e.to_string());
    z.start_file(THEME_JSON, opts).map_err(io)?;
    z.write_all(theme_json(&pkg.name, &pkg.theme).as_bytes())?;
    if let (Some(b), Some(img)) = (&pkg.theme.overrides.background, &pkg.image) {
        z.start_file(b.image.as_str(), opts).map_err(io)?;
        z.write_all(img)?;
    }
    if let Some(p) = &pkg.preview {
        z.start_file(PREVIEW, opts).map_err(io)?;
        z.write_all(p)?;
    }
    z.finish().map_err(io)?;
    Ok(out.into_inner())
}

/// Reads a zip file, a folder or a bare `theme.json`, by what the path is.
pub fn read_path(path: &Path) -> Result<Package, Vec<Problem>> {
    if path.is_dir()
        || path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
    {
        return read_folder(path);
    }
    let bytes = read_limited(path, MAX_TOTAL).map_err(|p| vec![p])?;
    read_zip(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::overrides::{Background, Density, Fit};
    use crate::theme::presets::PRESETS;

    /// A PNG header (only the header matters to the sniffer).
    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        b.extend(w.to_be_bytes());
        b.extend(h.to_be_bytes());
        b.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
        b
    }

    fn sample() -> Package {
        let mut theme = PRESETS[2].theme();
        theme.overrides.accent = Rgb::from_hex("#2a9d8f");
        theme.overrides.density = Some(Density::Compact);
        theme.overrides.font = Some("Inter".into());
        theme.overrides.background = Some(Background {
            image: "background.png".into(),
            fit: Fit::Contain,
            blur: 4.0,
            dim: 0.2,
        });
        Package {
            name: "Quiet".into(),
            theme,
            image: Some(png(10, 10)),
            preview: Some(png(4, 4)),
        }
    }

    fn zip_with(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        let mut z = zip::ZipWriter::new(&mut out);
        let o = zip::write::SimpleFileOptions::default();
        for (n, d) in entries {
            z.start_file(*n, o).unwrap();
            z.write_all(d).unwrap();
        }
        z.finish().unwrap();
        out.into_inner()
    }

    #[test]
    fn zip_round_trips() {
        let p = sample();
        let back = read_zip(&write_zip(&p).unwrap()).unwrap();
        assert_eq!(back.name, "Quiet");
        assert_eq!(back.theme.overrides, p.theme.overrides);
        assert_eq!(back.image, p.image);
        assert_eq!(back.preview, p.preview);
        assert_eq!(back.theme.dots.len(), p.theme.dots.len());
    }

    #[test]
    fn folder_round_trips() {
        let dir = std::env::temp_dir().join(format!("onyxtheme-{}.onyxtheme", std::process::id()));
        let p = sample();
        write_folder(&p, &dir).unwrap();
        let back = read_folder(&dir).unwrap();
        assert_eq!(back.theme.overrides, p.theme.overrides);
        assert_eq!(read_path(&dir.join("theme.json")).unwrap().name, "Quiet");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn errors_have_line_and_column() {
        let text = "{\n  \"version\": 1,\n  \"accent\": \"red\",\n  \"cornerRadius\": 99\n}";
        let e = parse_theme_json(text).unwrap_err();
        assert_eq!((e[0].line, e[0].column), (3, 3));
        assert!(e[0].message.contains("accent"));
        assert_eq!(e[1].line, 4);
        let e = parse_theme_json("{\n \"version\": 1,\n oops").unwrap_err();
        assert_eq!(e[0].line, 3);
    }

    #[test]
    fn unknown_fields_are_ignored_and_newer_versions_refused() {
        assert!(parse_theme_json(r#"{"version":1,"future":{"a":1},"name":"x"}"#).is_ok());
        let e = parse_theme_json(r#"{"version":2}"#).unwrap_err();
        assert!(e[0].message.contains("newer"));
        assert!(parse_theme_json(r#"{"name":"x"}"#).is_err());
    }

    #[test]
    fn urls_and_paths_are_refused_as_images() {
        for img in [
            "http://x.test/a.png",
            "../a.png",
            "/etc/a.png",
            "a.svg",
            "javascript:1.png",
        ] {
            let t = format!(r#"{{"version":1,"background":{{"image":"{img}"}}}}"#);
            assert!(parse_theme_json(&t).is_err(), "{img}");
        }
    }

    #[test]
    fn finder_zip_with_one_top_level_folder_imports() {
        let p = sample();
        let json = theme_json(&p.name, &p.theme);
        let img = p.image.clone().unwrap();
        let image_name = p.theme.overrides.background.as_ref().unwrap().image.clone();
        let wrapped = format!("Quiet.onyxtheme/{image_name}");
        let z = zip_with(&[
            ("Quiet.onyxtheme/theme.json", json.as_bytes()),
            (&wrapped, &img),
            ("__MACOSX/Quiet.onyxtheme/._theme.json", b"junk"),
        ]);
        let back = read_zip(&z).unwrap();
        assert_eq!(back.name, "Quiet");
        assert_eq!(back.image, Some(img));
        // Two folders, or a folder next to a bare file, is not a wrapped theme.
        let z = zip_with(&[("a/theme.json", json.as_bytes()), ("b/x.png", b"x")]);
        assert!(read_zip(&z).is_err());
        let z = zip_with(&[
            ("a/theme.json", json.as_bytes()),
            ("theme.json", json.as_bytes()),
        ]);
        assert_eq!(read_zip(&z).unwrap().name, "Quiet");
        // Validation still applies inside the folder, and deeper levels are ignored.
        let z = zip_with(&[("a/theme.json", json.as_bytes()), ("a/../evil.png", b"x")]);
        assert!(read_zip(&z).is_err());
        let z = zip_with(&[("a/theme.json", json.as_bytes()), ("a/deeper/x.png", b"x")]);
        assert!(read_zip(&z).is_ok());
    }

    #[test]
    fn malicious_zip_names_are_refused() {
        let json = theme_json("x", &SpaceTheme::default());
        for name in ["../evil.png", "/abs.png", "a/../../b.png", "..\\x.png"] {
            let z = zip_with(&[("theme.json", json.as_bytes()), (name, b"x")]);
            assert!(read_zip(&z).is_err(), "{name}");
        }
    }

    #[test]
    fn oversize_and_bombs_are_refused() {
        let json = theme_json("x", &SpaceTheme::default());
        let mut pkg = sample();
        pkg.image = Some({
            let mut b = png(10, 10);
            b.resize(11 * 1024 * 1024, 0);
            b
        });
        // Zeros compress to almost nothing: the cap applies to what comes out.
        let z = write_zip(&pkg).unwrap();
        assert!((z.len() as u64) < MAX_TOTAL);
        assert!(read_zip(&z).is_err());
        let big = vec![b' '; 300 * 1024];
        let z = zip_with(&[("theme.json", &[json.as_bytes(), &big].concat())]);
        assert!(read_zip(&z).is_err());
        assert!(read_zip(&vec![0u8; 11 * 1024 * 1024]).is_err());
        assert!(read_zip(b"not a zip").is_err());
    }

    #[test]
    fn images_are_checked_by_content_and_size() {
        assert!(check_image(&png(4096, 4096)).is_ok());
        assert!(check_image(&png(4097, 10)).is_err());
        assert!(check_image(&png(0, 10)).is_err());
        assert!(check_image(b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>").is_err());
        assert!(check_image(b"GIF89a").is_err());
        let jpeg = [
            0xFF, 0xD8, 0xFF, 0xC0, 0, 17, 8, 0x01, 0x00, 0x02, 0x00, 3, 0, 0, 0, 0, 0, 0, 0, 0,
        ];
        assert_eq!(sniff_image(&jpeg).unwrap(), (ImageKind::Jpeg, 512, 256));
        let mut heic = vec![0, 0, 0, 24];
        heic.extend(b"ftypheic");
        heic.extend([0; 4]);
        heic.extend(b"ispe");
        heic.extend([0; 4]);
        heic.extend(800u32.to_be_bytes());
        heic.extend(600u32.to_be_bytes());
        assert_eq!(sniff_image(&heic).unwrap(), (ImageKind::Heic, 800, 600));
        // A small thumbnail listed before the primary image does not hide its size.
        let ispe = |w: u32, h: u32| {
            let mut x = vec![0, 0, 0, 20];
            x.extend(b"ispe");
            x.extend([0; 4]);
            x.extend(w.to_be_bytes());
            x.extend(h.to_be_bytes());
            x
        };
        let mut meta = ispe(160, 120);
        meta.extend(ispe(9000, 6000));
        let mut big = vec![0, 0, 0, 16];
        big.extend(b"ftypheic");
        big.extend([0; 4]);
        big.extend(((meta.len() + 12) as u32).to_be_bytes());
        big.extend(b"meta");
        big.extend([0; 4]);
        big.extend(meta);
        assert!(heic_meta(&big).is_some(), "the meta box is found");
        assert_eq!(sniff_image(&big).unwrap(), (ImageKind::Heic, 9000, 6000));
        assert!(check_image(&big).is_err());
        // A file named .png whose bytes are not an image is refused.
        let mut pkg = sample();
        pkg.image = Some(b"hello".to_vec());
        assert!(read_zip(&write_zip(&pkg).unwrap()).is_err());
    }

    #[test]
    fn missing_image_drops_only_the_background() {
        let json = theme_json("x", &sample().theme);
        let z = zip_with(&[("theme.json", json.as_bytes())]);
        let p = read_zip(&z).unwrap();
        assert_eq!(p.theme.overrides.background, None);
        assert!(p.theme.overrides.accent.is_some());
    }

    #[test]
    fn deep_nesting_does_not_overflow() {
        let t = format!(
            r#"{{"version":1,"x":{}{}}}"#,
            "[".repeat(10_000),
            "]".repeat(10_000)
        );
        assert!(parse_theme_json(&t).is_err());
    }
}
