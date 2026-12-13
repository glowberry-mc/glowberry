//! Only the three counters stay with the player. Merge them into vanilla's
//! statistics file on the IO thread, preserving every other statistic.

use glowberry_data::WORLD_VERSION;
use serde_json::{Value, json};
use std::io;

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct Rest {
    pub since_rest: i32,
    pub beds: i32,
    pub straw_beds: i32,
    unreadable: bool,
}

const KEYS: [&str; 3] = [
    "minecraft:time_since_rest",
    "minecraft:sleep_in_bed",
    "minecraft:sleep_in_straw_bed",
];

fn document(bytes: Option<&[u8]>) -> io::Result<Value> {
    let Some(bytes) = bytes else {
        return Ok(json!({"DataVersion": WORLD_VERSION, "stats": {}}));
    };
    let root: Value = serde_json::from_slice(bytes)?;
    let stats = &root["stats"];
    if !stats.is_object()
        || stats
            .get("minecraft:custom")
            .is_some_and(|v| !v.is_object())
    {
        return Err(io::Error::other("invalid statistics file"));
    }
    Ok(root)
}

impl Rest {
    pub fn entries(self) -> [(&'static str, i32); 3] {
        [
            (KEYS[0], self.since_rest),
            (KEYS[1], self.beds),
            (KEYS[2], self.straw_beds),
        ]
    }

    pub fn path(uuid: u128) -> String {
        format!("players/stats/{}.json", uuid::Uuid::from_u128(uuid))
    }

    pub fn decode(bytes: io::Result<Option<&[u8]>>) -> Self {
        match bytes.and_then(document) {
            Ok(root) => {
                let custom = &root["stats"]["minecraft:custom"];
                let [since_rest, beds, straw_beds] = KEYS.map(|key| {
                    custom[key]
                        .as_i64()
                        .and_then(|n| i32::try_from(n).ok())
                        .unwrap_or_default()
                });
                Self {
                    since_rest,
                    beds,
                    straw_beds,
                    unreadable: false,
                }
            }
            Err(e) => {
                tracing::warn!("leaving unreadable player statistics alone: {e}");
                Self {
                    unreadable: true,
                    ..Self::default()
                }
            }
        }
    }

    pub fn merge(self, bytes: Option<&[u8]>) -> io::Result<Option<Vec<u8>>> {
        if self.unreadable {
            return Ok(None);
        }
        let mut root = document(bytes)?;
        for (key, value) in self.entries() {
            root["stats"]["minecraft:custom"][key] = value.into();
        }
        Ok(Some(serde_json::to_vec(&root)?))
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Rest {
    fn bytes(path: &std::path::Path) -> io::Result<Option<Vec<u8>>> {
        match std::fs::read(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            result => result.map(Some),
        }
    }

    pub fn read(world: &std::path::Path, uuid: u128) -> Self {
        match Self::bytes(&world.join(Self::path(uuid))) {
            Ok(bytes) => Self::decode(Ok(bytes.as_deref())),
            Err(e) => Self::decode(Err(e)),
        }
    }

    pub fn write(self, world: &std::path::Path, uuid: u128) -> io::Result<()> {
        use std::{fs, io::Write};
        if self.unreadable {
            return Ok(());
        }
        let path = world.join(Self::path(uuid));
        let Some(bytes) = self.merge(Self::bytes(&path)?.as_deref())? else {
            return Ok(());
        };
        fs::create_dir_all(path.parent().unwrap())?;
        let temp = path.with_extension("json.tmp");
        let mut file = fs::File::create(&temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        fs::rename(temp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updating_rest_preserves_other_statistics_and_leaves_bad_files_alone() {
        let bytes = br#"{"stats":{"minecraft:custom":{"minecraft:jump":23,"minecraft:sleep_in_bed":7},"minecraft:mined":{"minecraft:stone":8}}}"#;
        let mut rest = Rest::decode(Ok(Some(bytes)));
        rest.beds += 1;
        let updated = rest.merge(Some(bytes)).unwrap().unwrap();
        let root = document(Some(&updated)).unwrap();
        let stats = &root["stats"];
        assert_eq!(stats["minecraft:custom"]["minecraft:sleep_in_bed"], 8);
        assert_eq!(stats["minecraft:custom"]["minecraft:jump"], 23);
        assert_eq!(stats["minecraft:mined"]["minecraft:stone"], 8);
        let broken = Rest::decode(Ok(Some(b"{")));
        assert!(broken.merge(None).unwrap().is_none());
    }
}
