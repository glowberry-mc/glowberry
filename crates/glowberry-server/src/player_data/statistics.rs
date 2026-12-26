//! The IO thread merges known counters into the original JSON. Names from
//! unloaded mods never need to occupy memory on the game thread.
use glowberry_data::{StaticRegistry, WORLD_VERSION, stat_type as family};
use glowberry_protocol::packets::play::Statistic;
use serde_json::{Value, json};
use std::io;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Counter {
    family: u8,
    changed: bool,
    id: u16,
    value: i32,
}

#[derive(Default, Clone, Debug, PartialEq)]
pub struct Statistics {
    entries: Vec<Counter>,
    unreadable: bool,
    pub(crate) tracked: Vec<Tracked>,
    pub(crate) scores_changed: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Tracked {
    pub objective: usize,
    pub source: Source,
    pub delta: Option<i32>,
    pub reset: bool,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Source {
    Stat(u8, u16),
    Health,
    Food,
    Air,
    Armour,
    Level,
    Xp,
}

pub(crate) fn registry(kind: u8) -> Option<&'static StaticRegistry> {
    StaticRegistry::get(match kind {
        family::CUSTOM => "minecraft:custom_stat",
        family::MINED => "minecraft:block",
        family::KILLED | family::KILLED_BY => "minecraft:entity_type",
        family::CRAFTED | family::USED | family::BROKEN | family::PICKED_UP | family::DROPPED => {
            "minecraft:item"
        }
        _ => return None,
    })
}

fn document(bytes: Option<&[u8]>) -> io::Result<Value> {
    let Some(bytes) = bytes else {
        return Ok(json!({"stats": {}}));
    };
    let root: Value = serde_json::from_slice(bytes)?;
    let stats = &root["stats"];
    if !stats.is_object() {
        return Err(io::Error::other("invalid statistics file"));
    }
    Ok(root)
}

impl Statistics {
    pub(crate) fn criterion(key: &str) -> Option<(u8, u16)> {
        let (family, name) = key.split_once(':')?;
        let family =
            StaticRegistry::get("minecraft:stat_type")?.id_of(&family.replacen('.', ":", 1))? as u8;
        let id = registry(family)?.id_of(&name.replacen('.', ":", 1))? as u16;
        Some((family, id))
    }
    fn counter(&mut self, family: u8, id: u16) -> &mut Counter {
        let i = self
            .entries
            .binary_search_by_key(&(family, id), |c| (c.family, c.id))
            .unwrap_or_else(|i| {
                self.entries.insert(
                    i,
                    Counter {
                        family,
                        id,
                        changed: true,
                        value: 0,
                    },
                );
                i
            });
        &mut self.entries[i]
    }

    pub fn add(&mut self, family: u8, id: u16, amount: i32) {
        if amount <= 0 {
            return;
        }
        let c = self.counter(family, id);
        let new = c.value.saturating_add(amount);
        c.change(new);
        for watch in &mut self.tracked {
            if let Source::Stat(kind, key) = watch.source
                && kind == family
                && (key == id || key == u16::MAX)
            {
                self.scores_changed = true;
                watch.delta = Some(watch.delta.unwrap_or_default().wrapping_add(amount));
            }
        }
    }

    /// A quick move can award an empty result. Vanilla saves the zero entry.
    pub fn empty_craft(&mut self) {
        self.counter(
            family::CRAFTED,
            glowberry_protocol::item::ItemStack::EMPTY.item().0,
        );
    }

    pub fn custom(&mut self, id: u16) {
        self.add(family::CUSTOM, id, 1);
    }

    pub fn reset(&mut self, id: u16) {
        self.counter(family::CUSTOM, id).change(0);
        for watch in &mut self.tracked {
            if watch.source == Source::Stat(family::CUSTOM, id) {
                self.scores_changed = true;
                watch.reset = true;
                watch.delta = Some(0)
            }
        }
    }

    pub fn get(&self, family: u8, id: u16) -> i32 {
        self.entries
            .iter()
            .find(|c| (c.family, c.id) == (family, id))
            .map_or(0, |c| c.value)
    }

    pub fn take_changes(&mut self) -> Vec<Statistic> {
        self.entries
            .iter_mut()
            .filter_map(|c| {
                std::mem::take(&mut c.changed).then_some(Statistic {
                    family: c.family,
                    id: c.id,
                    value: c.value,
                })
            })
            .collect()
    }

    pub fn path(uuid: u128) -> String {
        format!("players/stats/{}.json", uuid::Uuid::from_u128(uuid))
    }

    pub fn decode(bytes: io::Result<Option<&[u8]>>) -> Self {
        match bytes.and_then(document) {
            Ok(root) => {
                let families = StaticRegistry::get("minecraft:stat_type").unwrap();
                let mut stats = Self::default();
                for (key, values) in root["stats"].as_object().unwrap() {
                    let Some(kind) = families.id_of(key).and_then(|n| u8::try_from(n).ok()) else {
                        continue;
                    };
                    let Some(ids) = registry(kind) else { continue };
                    let Some(values) = values.as_object() else {
                        return Self {
                            unreadable: true,
                            ..Self::default()
                        };
                    };
                    for (name, value) in values {
                        let Some(id) = ids.id_of(name).and_then(|n| u16::try_from(n).ok()) else {
                            continue;
                        };
                        let Some(value) = value.as_i64().and_then(|n| i32::try_from(n).ok()) else {
                            return Self {
                                unreadable: true,
                                ..Self::default()
                            };
                        };
                        stats.entries.push(Counter {
                            family: kind,
                            id,
                            value,
                            changed: true,
                        });
                    }
                }
                stats.entries.sort_unstable_by_key(|c| (c.family, c.id));
                stats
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
        root["DataVersion"] = WORLD_VERSION.into();
        let families = StaticRegistry::get("minecraft:stat_type").unwrap();
        for c in self.entries {
            let family = families.entries[usize::from(c.family)];
            let key = registry(c.family).unwrap().entries[usize::from(c.id)];
            let values = &mut root["stats"][family];
            if !values.is_null() && !values.is_object() {
                return Err(io::Error::other("invalid statistic family"));
            }
            values[key] = c.value.into();
        }
        Ok(Some(serde_json::to_vec(&root)?))
    }
}

impl Counter {
    fn change(&mut self, value: i32) {
        self.changed = true;
        self.value = value;
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Statistics {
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

    const _: () = assert!(size_of::<Counter>() <= 8);

    #[test]
    fn sparse_counters_send_absolute_changes_once() {
        use glowberry_data::custom_stat::JUMP;
        let mut stats = Statistics::default();
        assert_eq!(stats.entries.capacity(), 0);
        stats.add(family::CUSTOM, JUMP, i32::MAX - 2);
        assert_eq!(stats.take_changes()[0].value, i32::MAX - 2);
        stats.add(family::CUSTOM, JUMP, 7);
        assert_eq!(stats.take_changes()[0].value, i32::MAX);
        assert!(stats.take_changes().is_empty());
        stats.reset(JUMP);
        assert_eq!(stats.take_changes()[0].value, 0);
    }

    #[test]
    fn updating_rest_preserves_other_statistics_and_leaves_bad_files_alone() {
        let bytes = br#"{"DataVersion":1,"stats":{"minecraft:custom":{"minecraft:jump":23,"minecraft:sleep_in_bed":7},"minecraft:mined":{"minecraft:stone":8,"other:ore":13}}}"#;
        let mut rest = Statistics::decode(Ok(Some(bytes)));
        rest.custom(glowberry_data::custom_stat::SLEEP_IN_BED);
        let updated = rest.merge(Some(bytes)).unwrap().unwrap();
        let root = document(Some(&updated)).unwrap();
        assert_eq!(root["DataVersion"], WORLD_VERSION);
        let stats = &root["stats"];
        assert_eq!(stats["minecraft:custom"]["minecraft:sleep_in_bed"], 8);
        assert_eq!(stats["minecraft:custom"]["minecraft:jump"], 23);
        assert_eq!(stats["minecraft:mined"]["minecraft:stone"], 8);
        assert_eq!(stats["minecraft:mined"]["other:ore"], 13);
        let broken = Statistics::decode(Ok(Some(b"{")));
        assert!(broken.merge(None).unwrap().is_none());
    }
}
