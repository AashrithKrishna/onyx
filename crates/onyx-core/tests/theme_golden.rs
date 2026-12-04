use onyx_core::model::StructureFile;
use onyx_core::theme::SpaceTheme;
use onyx_core::theme::nook::{accent_color, from_nook, oklch_hue};
use serde_json::{Value, json};

const NOOK: &str = include_str!("fixtures/nook-themes.json");
const GOLDEN_PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/onyx-themes-golden.json"
);

fn fixtures() -> Vec<Value> {
    serde_json::from_str(NOOK).unwrap()
}

fn rounded(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

/// A theme as plain JSON for the golden file.
fn flat(t: &SpaceTheme) -> Value {
    json!({
        "harmony": serde_json::to_value(t.harmony).unwrap(),
        "scheme": serde_json::to_value(t.scheme).unwrap(),
        "texture_kind": serde_json::to_value(t.texture_kind).unwrap(),
        "opacity": rounded(t.opacity),
        "texture": rounded(t.texture),
        "dots": t.dots.iter().map(|d| json!({
            "rgb": d.rgb.to_u8(),
            "x": rounded(d.position.x),
            "y": rounded(d.position.y),
            "primary": d.primary,
            "lightness": d.lightness,
            "kind": format!("{:?}", d.kind),
        })).collect::<Vec<_>>(),
    })
}

fn close(a: &Value, b: &Value, path: &str) {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            let (x, y) = (x.as_f64().unwrap(), y.as_f64().unwrap());
            // Colour channels are integers (±1); positions and opacity are fractions.
            let tol = if x.fract() == 0.0 && y.fract() == 0.0 {
                1.0
            } else {
                0.005
            };
            assert!((x - y).abs() <= tol, "{path}: {x} vs {y}");
        }
        (Value::Array(x), Value::Array(y)) => {
            assert_eq!(x.len(), y.len(), "{path}: length");
            for (i, (p, q)) in x.iter().zip(y).enumerate() {
                close(p, q, &format!("{path}[{i}]"));
            }
        }
        (Value::Object(x), Value::Object(y)) => {
            assert_eq!(x.len(), y.len(), "{path}: keys");
            for (k, v) in x {
                close(v, &y[k], &format!("{path}.{k}"));
            }
        }
        _ => assert_eq!(a, b, "{path}"),
    }
}

#[test]
fn nook_themes_convert_to_golden() {
    let actual: Vec<Value> = fixtures()
        .iter()
        .map(|f| {
            let t = from_nook(&f["theme"]).expect("a fixture theme converts");
            json!({"name": f["name"], "theme": flat(&t)})
        })
        .collect();
    if std::env::var_os("ONYX_WRITE_GOLDEN").is_some() {
        let mut text = serde_json::to_string_pretty(&actual).unwrap();
        text.push('\n');
        std::fs::write(GOLDEN_PATH, text).unwrap();
    }
    let golden: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string(GOLDEN_PATH).unwrap()).unwrap();
    close(&Value::Array(actual), &Value::Array(golden), "golden");
}

const BAD: [&str; 6] = [
    r#""x""#,
    "null",
    "{}",
    r#"{"points":"no"}"#,
    r#"{"gradient":{"angle":1}}"#,
    "[1,2]",
];

#[test]
fn bad_themes_load_as_none_and_the_file_still_loads() {
    let base: Value =
        serde_json::from_str(include_str!("fixtures/nook-v2-structure.json")).unwrap();
    let items = base["items"].as_array().unwrap().len();
    for bad in BAD {
        let mut file = base.clone();
        file["spaces"][0]["theme"] = serde_json::from_str(bad).unwrap();
        let decoded: StructureFile = serde_json::from_value(file).unwrap();
        assert!(decoded.spaces[0].theme.is_none(), "{bad}");
        assert_eq!(decoded.spaces.len(), 2);
        assert_eq!(decoded.items.len(), items);
    }
    // A bad field on an otherwise good Nook theme falls back to Nook's default for it.
    let t = from_nook(&json!({"points":[{"x":0.4,"y":0.3}],"intensity":"NaN","mode":3})).unwrap();
    assert!((t.opacity - 0.6).abs() < 1e-9);
    // A Zen theme that cannot decode is dropped too.
    let mut file = base.clone();
    file["spaces"][0]["theme"] = json!({"type":"gradient","gradientColors":"no"});
    let decoded: StructureFile = serde_json::from_value(file).unwrap();
    assert!(decoded.spaces[0].theme.is_none());
}

#[test]
fn converted_theme_keeps_hue() {
    for f in fixtures() {
        let theme = &f["theme"];
        if theme.get("tone").is_some() {
            continue;
        }
        let p = &theme["points"][0];
        let (x, y) = (p["x"].as_f64().unwrap(), p["y"].as_f64().unwrap());
        if (x - 0.5).hypot(y - 0.5) < 0.2 {
            continue; // near the centre the hue is not defined
        }
        let t = from_nook(theme).unwrap();
        let (got, want) = (oklch_hue(t.dots[0].rgb), oklch_hue(accent_color(x, y)));
        let diff = (got - want).abs();
        assert!(
            diff.min(360.0 - diff) < 10.0,
            "{}: {got} vs {want}",
            f["name"]
        );
    }
}

#[test]
fn zen_theme_round_trips_through_space_record() {
    let mut base: Value =
        serde_json::from_str(include_str!("fixtures/nook-v2-structure.json")).unwrap();
    let t = from_nook(&fixtures()[7]["theme"]).unwrap();
    base["spaces"][0]["theme"] = serde_json::to_value(&t).unwrap();
    let file: StructureFile = serde_json::from_value(base).unwrap();
    // serde_json's float parsing can differ in the last bit, so compare rounded.
    assert_eq!(flat(file.spaces[0].theme.as_ref().unwrap()), flat(&t));
    let again: StructureFile =
        serde_json::from_str(&serde_json::to_string(&file).unwrap()).unwrap();
    assert_eq!(flat(again.spaces[0].theme.as_ref().unwrap()), flat(&t));
}
