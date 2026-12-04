//! Helpers that match the JSON Swift's `JSONEncoder` writes for NookTabsCore types.
//!
//! - `Date` is seconds since 2001-01-01T00:00:00Z as an `f64`.
//! - UUIDs are uppercase hyphenated strings: read in either case, written uppercase.
//! - A `[UUID: T]` dictionary is a flat array `[k1, v1, k2, v2, …]`.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::marker::PhantomData;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::{Deserialize, Deserializer, SeqAccess, Visitor};
use serde::ser::{Serialize, SerializeSeq, Serializer};
use uuid::Uuid;

/// Apple-epoch seconds (Swift's `Date` reference date).
pub type Date = f64;

/// Unix seconds at 2001-01-01T00:00:00Z.
pub const APPLE_EPOCH_OFFSET: f64 = 978_307_200.0;

pub fn now() -> Date {
    let unix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    from_unix(unix)
}

pub fn to_unix(date: Date) -> f64 {
    date + APPLE_EPOCH_OFFSET
}

pub fn from_unix(unix: f64) -> Date {
    unix - APPLE_EPOCH_OFFSET
}

/// Serializes a UUID uppercase; `Uuid`'s own `Deserialize` already reads either case.
struct Upper<'a>(&'a Uuid);

impl Serialize for Upper<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.0.hyphenated().encode_upper(&mut Uuid::encode_buffer()))
    }
}

/// `#[serde(with = "uuid_upper")]` for `Uuid`.
pub mod uuid_upper {
    use super::*;
    pub fn serialize<S: Serializer>(id: &Uuid, s: S) -> Result<S::Ok, S::Error> {
        Upper(id).serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Uuid, D::Error> {
        Uuid::deserialize(d)
    }
}

/// `#[serde(with = "uuid_upper_opt")]` for `Option<Uuid>`.
pub mod uuid_upper_opt {
    use super::*;
    pub fn serialize<S: Serializer>(id: &Option<Uuid>, s: S) -> Result<S::Ok, S::Error> {
        id.as_ref().map(Upper).serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Uuid>, D::Error> {
        Option::<Uuid>::deserialize(d)
    }
}

/// `#[serde(with = "uuid_set")]` for `HashSet<Uuid>` (Swift `Set<UUID>`: a JSON array).
pub mod uuid_set {
    use super::*;
    pub fn serialize<S: Serializer>(set: &HashSet<Uuid>, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(set.iter().map(Upper))
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<HashSet<Uuid>, D::Error> {
        HashSet::deserialize(d)
    }
}

/// `#[serde(with = "uuid_set_opt")]` for `Option<HashSet<Uuid>>`.
pub mod uuid_set_opt {
    use super::*;
    pub fn serialize<S: Serializer>(set: &Option<HashSet<Uuid>>, s: S) -> Result<S::Ok, S::Error> {
        match set {
            Some(set) => uuid_set::serialize(set, s),
            None => s.serialize_none(),
        }
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<HashSet<Uuid>>, D::Error> {
        Option::deserialize(d)
    }
}

/// A map value inside a flat `[UUID: T]` array. Only `Uuid` needs special casing (uppercase).
pub trait FlatValue: Sized {
    fn write<S: SerializeSeq>(&self, seq: &mut S) -> Result<(), S::Error>;
    fn read<'de, A: SeqAccess<'de>>(seq: &mut A) -> Result<Option<Self>, A::Error>;
}

macro_rules! plain_flat_value {
    ($($t:ty),*) => {$(
        impl FlatValue for $t {
            fn write<S: SerializeSeq>(&self, seq: &mut S) -> Result<(), S::Error> {
                seq.serialize_element(self)
            }
            fn read<'de, A: SeqAccess<'de>>(seq: &mut A) -> Result<Option<Self>, A::Error> {
                seq.next_element()
            }
        }
    )*};
}

plain_flat_value!(f64, crate::device::OpenPage, HashSet<url::Url>);

impl FlatValue for Uuid {
    fn write<S: SerializeSeq>(&self, seq: &mut S) -> Result<(), S::Error> {
        seq.serialize_element(&Upper(self))
    }
    fn read<'de, A: SeqAccess<'de>>(seq: &mut A) -> Result<Option<Self>, A::Error> {
        seq.next_element()
    }
}

/// `#[serde(with = "flat_map")]` for `HashMap<Uuid, V>`.
pub mod flat_map {
    use super::*;

    pub fn serialize<V: FlatValue, S: Serializer>(
        map: &HashMap<Uuid, V>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        let mut seq = s.serialize_seq(Some(map.len() * 2))?;
        for (k, v) in map {
            seq.serialize_element(&Upper(k))?;
            v.write(&mut seq)?;
        }
        seq.end()
    }

    pub fn deserialize<'de, V: FlatValue, D: Deserializer<'de>>(
        d: D,
    ) -> Result<HashMap<Uuid, V>, D::Error> {
        struct FlatVisitor<V>(PhantomData<V>);
        impl<'de, V: FlatValue> Visitor<'de> for FlatVisitor<V> {
            type Value = HashMap<Uuid, V>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a flat [key, value, …] array")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut map = HashMap::new();
                while let Some(k) = seq.next_element::<Uuid>()? {
                    let v = V::read(&mut seq)?
                        .ok_or_else(|| serde::de::Error::custom("key without a value"))?;
                    map.insert(k, v);
                }
                Ok(map)
            }
        }
        d.deserialize_seq(FlatVisitor(PhantomData))
    }
}

/// `#[serde(with = "flat_map_opt")]` for `Option<HashMap<Uuid, V>>`.
pub mod flat_map_opt {
    use super::*;

    pub fn serialize<V: FlatValue, S: Serializer>(
        map: &Option<HashMap<Uuid, V>>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        match map {
            Some(map) => flat_map::serialize(map, s),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, V: FlatValue, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Option<HashMap<Uuid, V>>, D::Error> {
        #[derive(serde::Deserialize)]
        struct Wrap<V: FlatValue>(#[serde(with = "flat_map")] HashMap<Uuid, V>);
        Ok(Option::<Wrap<V>>::deserialize(d)?.map(|w| w.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Serialize, serde::Deserialize, PartialEq, Debug)]
    struct Probe {
        #[serde(with = "uuid_upper")]
        id: Uuid,
        #[serde(with = "flat_map")]
        map: HashMap<Uuid, Uuid>,
    }

    #[test]
    fn reads_lowercase_writes_uppercase() {
        let json = r#"{"id":"abcdef00-0000-4000-8000-00000000000a","map":["abcdef00-0000-4000-8000-00000000000b","abcdef00-0000-4000-8000-00000000000c"]}"#;
        let probe: Probe = serde_json::from_str(json).unwrap();
        assert_eq!(
            serde_json::to_string(&probe).unwrap(),
            json.to_uppercase()
                .replace("\"ID\"", "\"id\"")
                .replace("\"MAP\"", "\"map\"")
        );
    }

    #[test]
    fn flat_map_rejects_dangling_key() {
        let json = r#"{"id":"abcdef00-0000-4000-8000-00000000000a","map":["abcdef00-0000-4000-8000-00000000000b"]}"#;
        assert!(serde_json::from_str::<Probe>(json).is_err());
    }
}
