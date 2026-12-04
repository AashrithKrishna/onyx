//! Schema migrations for `structure.json` and `device.json`, run on the raw JSON between parse
//! and `repair()`. Pure: the store keeps the backup.

use serde_json::Value;

use crate::model::SCHEMA_VERSION;

/// Brings a structure file from schema `from` up to `SCHEMA_VERSION`.
pub fn migrate_structure(v: Value, from: u32) -> Value {
    migrate(v, from)
}

/// Brings a device file from schema `from` up to `SCHEMA_VERSION`.
pub fn migrate_device(v: Value, from: u32) -> Value {
    migrate(v, from)
}

fn migrate(mut v: Value, from: u32) -> Value {
    if from >= SCHEMA_VERSION {
        return v;
    }
    // 0 (Nook) → 1 → 2 change no shape: 2 only adds the optional `profileIcon`.
    // 2 → 3 stores themes in Zen's model; `theme::nook::deserialize_theme` converts Nook's
    // shape during the typed decode, so the raw JSON needs no change here.
    if let Some(map) = v.as_object_mut() {
        map.insert("schemaVersion".into(), Value::from(SCHEMA_VERSION));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    const V1: &str = include_str!("../tests/fixtures/onyx-v1-structure.json");

    #[test]
    fn v1_fixture_migrates_to_current_unchanged_except_schema() {
        let before: Value = serde_json::from_str(V1).unwrap();
        assert_eq!(before["schemaVersion"], 1);
        let after = migrate_structure(before.clone(), 1);
        assert_eq!(after["schemaVersion"], SCHEMA_VERSION);
        let mut expected = before;
        expected["schemaVersion"] = Value::from(SCHEMA_VERSION);
        assert_eq!(after, expected);
        // Typed decode still works and the device side behaves the same.
        let file: crate::model::StructureFile = serde_json::from_value(after.clone()).unwrap();
        assert_eq!(file.schema_version, Some(3));
        assert_eq!(migrate_structure(after.clone(), SCHEMA_VERSION), after);
        let device = serde_json::json!({"schemaVersion": 1, "x": [1]});
        assert_eq!(
            migrate_device(device, 1),
            serde_json::json!({"schemaVersion": 3, "x": [1]})
        );
    }

    #[test]
    fn v2_nook_theme_becomes_typed_at_3() {
        let mut v2: Value = serde_json::from_str(V1).unwrap();
        v2["schemaVersion"] = Value::from(2);
        v2["spaces"][0]["theme"] = serde_json::json!({
            "colorCount": 2, "grain": 0.25, "intensity": 0.5, "mode": "dark",
            "overlay": "sand", "points": [{ "x": 0.448, "y": 0.205 }], "wheel": "complementary"
        });
        let after = migrate_structure(v2, 2);
        assert_eq!(after["schemaVersion"], 3);
        let file: crate::model::StructureFile = serde_json::from_value(after).unwrap();
        let encoded = serde_json::to_value(&file).unwrap();
        assert_eq!(encoded["spaces"][0]["theme"]["type"], "gradient");
    }
}
