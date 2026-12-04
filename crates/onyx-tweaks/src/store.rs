//! BoostStore: a JSON file of Boosts at a path the app gives us.
use std::io;
use std::path::PathBuf;

use serde::Deserialize;
use uuid::Uuid;

use crate::boost::{Boost, BoostError, MAX_BOOSTS};

pub struct BoostStore {
    path: PathBuf,
    boosts: Vec<Boost>,
}

/// One bad element drops only itself.
struct Lossy(Vec<Boost>);
impl<'de> Deserialize<'de> for Lossy {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = Vec::<serde_json::Value>::deserialize(d)?;
        Ok(Lossy(
            raw.into_iter()
                .filter_map(|v| serde_json::from_value::<Boost>(v).ok())
                .collect(),
        ))
    }
}

#[derive(Deserialize)]
struct File {
    boosts: Lossy,
}

impl BoostStore {
    /// Loads leniently: a missing or unreadable file is an empty store (the file is left as it
    /// is until the first `save`). Accepts `{"boosts":[…]}` or a bare array (Nook's shape).
    pub fn open(path: PathBuf) -> BoostStore {
        let boosts = std::fs::read(&path).ok().and_then(|bytes| {
            serde_json::from_slice::<File>(&bytes)
                .map(|f| f.boosts.0)
                .or_else(|_| serde_json::from_slice::<Lossy>(&bytes).map(|l| l.0))
                .ok()
        });
        let mut boosts: Vec<Boost> = boosts
            .unwrap_or_default()
            .into_iter()
            .filter(|b| !b.host.is_empty())
            .collect();
        boosts.truncate(MAX_BOOSTS);
        BoostStore { path, boosts }
    }

    pub fn boosts(&self) -> &[Boost] {
        &self.boosts
    }

    pub fn add(&mut self, boost: Boost) -> Result<(), BoostError> {
        boost.validate()?;
        if self.boosts.len() >= MAX_BOOSTS {
            return Err(BoostError::TooMany);
        }
        self.boosts.push(boost);
        Ok(())
    }

    /// Replaces the Boost with the same id. Returns false when there is none.
    pub fn update(&mut self, boost: Boost) -> Result<bool, BoostError> {
        boost.validate()?;
        Ok(match self.boosts.iter_mut().find(|b| b.id == boost.id) {
            Some(slot) => {
                *slot = boost;
                true
            }
            None => false,
        })
    }

    pub fn remove(&mut self, id: Uuid) -> bool {
        let n = self.boosts.len();
        self.boosts.retain(|b| b.id != id);
        self.boosts.len() != n
    }

    pub fn save(&self) -> io::Result<()> {
        let json =
            serde_json::to_vec_pretty(&serde_json::json!({ "schema": 1, "boosts": self.boosts }))
                .map_err(io::Error::other)?;
        onyx_store::atomic::write(&self.path, &json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(d: &tempfile::TempDir) -> PathBuf {
        d.path().join("boosts.json")
    }

    #[test]
    fn missing_file_is_empty_store() {
        let d = tempfile::tempdir().unwrap();
        assert!(BoostStore::open(path(&d)).boosts().is_empty());
    }

    #[test]
    fn save_then_open_round_trips() {
        let d = tempfile::tempdir().unwrap();
        let mut s = BoostStore::open(path(&d));
        let mut b = Boost::new("example.com");
        b.zaps = vec![".ad".into()];
        s.add(b.clone()).unwrap();
        s.save().unwrap();
        assert_eq!(BoostStore::open(path(&d)).boosts(), &[b]);
    }

    #[test]
    fn one_corrupt_boost_drops_only_itself() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(
            path(&d),
            r#"{"boosts":[{"host":"a.com"},{"host":5},{"name":"no host"},{"host":"b.com"}]}"#,
        )
        .unwrap();
        let s = BoostStore::open(path(&d));
        let hosts: Vec<_> = s.boosts().iter().map(|b| b.host.as_str()).collect();
        assert_eq!(hosts, ["a.com", "b.com"]);
    }

    #[test]
    fn garbage_file_is_empty_store_and_is_not_overwritten_until_save() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(path(&d), "not json").unwrap();
        let mut s = BoostStore::open(path(&d));
        assert!(s.boosts().is_empty());
        assert_eq!(std::fs::read_to_string(path(&d)).unwrap(), "not json");
        s.add(Boost::new("a.com")).unwrap();
        s.save().unwrap();
        assert_eq!(BoostStore::open(path(&d)).boosts().len(), 1);
    }

    #[test]
    fn add_refuses_201st_boost() {
        let d = tempfile::tempdir().unwrap();
        let mut s = BoostStore::open(path(&d));
        for _ in 0..MAX_BOOSTS {
            s.add(Boost::new("a.com")).unwrap();
        }
        assert_eq!(s.add(Boost::new("a.com")), Err(BoostError::TooMany));
    }

    #[test]
    fn accepts_bare_array_file() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(path(&d), r#"[{"host":"a.com","css":"b{}"}]"#).unwrap();
        assert_eq!(BoostStore::open(path(&d)).boosts()[0].css, "b{}");
    }

    #[test]
    fn update_and_remove() {
        let d = tempfile::tempdir().unwrap();
        let mut s = BoostStore::open(path(&d));
        let mut b = Boost::new("a.com");
        s.add(b.clone()).unwrap();
        b.name = "x".into();
        assert_eq!(s.update(b.clone()), Ok(true));
        assert_eq!(s.boosts()[0].name, "x");
        assert!(s.remove(b.id));
        assert_eq!(s.update(b), Ok(false));
    }
}
