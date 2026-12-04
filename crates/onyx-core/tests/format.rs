use onyx_core::device::DeviceFile;
use onyx_core::model::{ItemKind, Parent, StructureFile};
use onyx_core::swift_codable;
use uuid::Uuid;

const STRUCTURE: &str = include_str!("fixtures/nook-v2-structure.json");
const DEVICE: &str = include_str!("fixtures/nook-v2-device.json");

fn uuid(s: &str) -> Uuid {
    Uuid::parse_str(s).unwrap()
}

#[test]
fn decodes_nook_structure_fixture() {
    let file: StructureFile = serde_json::from_str(STRUCTURE).unwrap();
    assert_eq!(file.format_version, 2);
    assert_eq!(file.schema_version, None);
    assert_eq!(file.spaces.len(), 2);
    assert!(file.spaces[1].deleted_at.is_some());
    assert_eq!(file.items.len(), 5);
    let child = file
        .items
        .iter()
        .find(|i| i.id == uuid("AAAAAAAA-0000-4000-8000-000000000004"))
        .unwrap();
    assert_eq!(
        child.parent,
        Parent::Folder {
            item_id: uuid("AAAAAAAA-0000-4000-8000-000000000003")
        }
    );
    assert!(file.items[2].is_folder());
    assert!(matches!(file.items[0].kind, ItemKind::Tab { .. }));
    assert_eq!(file.items[1].display_title(), "Reading");
}

#[test]
fn decodes_nook_device_fixture() {
    let file: DeviceFile = serde_json::from_str(DEVICE).unwrap();
    assert_eq!(file.items.len(), 2);
    assert_eq!(file.state.windows[0].selected_item_by_space.len(), 2);
    assert_eq!(file.state.closed.len(), 2);
    assert_eq!(file.state.last_active.as_ref().unwrap().len(), 2);
    assert_eq!(file.state.open_pages.len(), 1);
    assert!(file.state.first_launch_completed);
}

fn round_trip<T: serde::Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug>(
    json: &str,
) {
    let first: T = serde_json::from_str(json).unwrap();
    let encoded = serde_json::to_string(&first).unwrap();
    let second: T = serde_json::from_str(&encoded).unwrap();
    assert_eq!(first, second);
    // Same JSON value as the source, modulo key order (and the order of set/map entries).
    let a: serde_json::Value = serde_json::from_str(json).unwrap();
    let b: serde_json::Value = serde_json::from_str(&encoded).unwrap();
    assert_eq!(normalize(a), normalize(b));
}

/// Swift `Set<UUID>` fields: hash-ordered, so compared sorted.
const SETS: &[&str] = &["openFolders", "collapsedPinned", "guarded"];
/// Swift `[UUID: T]` fields: flat arrays, compared as sorted key/value pairs.
const FLAT_MAPS: &[&str] = &[
    "openPages",
    "selectedItemBySpace",
    "lastActive",
    "liveDismissed",
];

/// Makes hash-ordered sets and flat maps compare equal; every other array keeps its order.
fn normalize(v: serde_json::Value) -> serde_json::Value {
    normalize_field("", v)
}

fn normalize_field(key: &str, v: serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match v {
        Value::Array(items) => {
            let mut items: Vec<Value> = items.into_iter().map(normalize).collect();
            if SETS.contains(&key) {
                items.sort_by_key(|v| v.to_string());
            } else if FLAT_MAPS.contains(&key) {
                let mut pairs: Vec<Value> =
                    items.chunks(2).map(|p| Value::Array(p.to_vec())).collect();
                pairs.sort_by_key(|p| p[0].to_string());
                items = pairs;
            }
            Value::Array(items)
        }
        // Themes are converted on load, so they don't round-trip byte for byte.
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(k, _)| k != "theme")
                .map(|(k, v)| {
                    let v = normalize_field(&k, v);
                    (k, v)
                })
                .collect(),
        ),
        // Integers and floats with equal value compare equal (Swift writes `1`, serde `1.0`).
        Value::Number(n) => serde_json::json!(n.as_f64().unwrap()),
        other => other,
    }
}

#[test]
fn round_trip_is_byte_stable_modulo_key_order() {
    round_trip::<StructureFile>(STRUCTURE);
    round_trip::<DeviceFile>(DEVICE);
}

#[test]
fn dates_use_apple_epoch() {
    // 2026-11-24T09:13:35Z
    let unix = swift_codable::to_unix(817_204_415.994_72);
    assert!((unix - 1_795_511_615.0).abs() <= 1.0, "{unix}");
    assert!((swift_codable::from_unix(unix) - 817_204_415.994_72).abs() < 1e-6);
}

#[test]
fn nook_theme_is_converted() {
    let file: StructureFile = serde_json::from_str(STRUCTURE).unwrap();
    let theme = file.spaces[0].theme.as_ref().unwrap();
    assert_eq!(theme.dots.len(), 2);
    assert_eq!(theme.harmony, onyx_core::theme::Harmony::Complementary);
    assert_eq!(theme.scheme, onyx_core::theme::Scheme::Dark);
    assert_eq!(theme.texture_kind, onyx_core::theme::Texture::Sand);
    assert!((theme.opacity - 0.55).abs() < 1e-9);
    let encoded = serde_json::to_value(&file).unwrap();
    assert_eq!(encoded["spaces"][0]["theme"]["type"], "gradient");
    assert!(encoded["spaces"][1].get("theme").is_none());
}

#[test]
fn writes_uppercase_uuids_and_schema_version() {
    let mut file: StructureFile =
        serde_json::from_str(&STRUCTURE.replace("AAAAAAAA", "aaaaaaaa")).unwrap();
    file.schema_version = Some(2);
    let encoded = serde_json::to_string(&file).unwrap();
    assert!(encoded.contains("\"schemaVersion\":2"));
    assert!(encoded.contains("AAAAAAAA-0000-4000-8000-000000000003"));
    assert!(!encoded.contains("aaaaaaaa-"));
}

#[test]
fn nook_fixture_decodes_without_profile_icon() {
    let file: StructureFile = serde_json::from_str(STRUCTURE).unwrap();
    assert!(file.spaces.iter().all(|s| s.profile_icon.is_none()));
    let encoded = serde_json::to_string(&file).unwrap();
    assert!(!encoded.contains("profileIcon"));
}

#[test]
fn profile_icon_round_trips() {
    let mut file: StructureFile = serde_json::from_str(STRUCTURE).unwrap();
    file.spaces[0].profile_icon = Some("image:0F0F0F0F-0000-4000-8000-000000000001".into());
    let encoded = serde_json::to_string(&file).unwrap();
    assert!(encoded.contains("\"profileIcon\":\"image:0F0F0F0F-0000-4000-8000-000000000001\""));
    let back: StructureFile = serde_json::from_str(&encoded).unwrap();
    assert_eq!(back, file);
}
