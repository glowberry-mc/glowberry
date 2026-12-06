//! `level.dat`: a gzipped compound whose `Data` holds the world's settings.
//!
//! 26.3 keeps little here: spawn, game time, version and brand history. Game
//! rules, clocks and world generation settings moved to `data/minecraft/`.
//! Unknown keys are kept, so a save only changes what PatinaMC sets.

use std::{
    fs::{self, File},
    io::{ErrorKind, Write},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use patinamc_nbt::{Compound, Limits, Tag};
use tracing::warn;

use crate::{Error, Result};

/// The Anvil format version vanilla writes as `version`.
const ANVIL_VERSION: i32 = 19133;

#[derive(Clone, Debug, PartialEq)]
pub struct LevelData {
    /// The `Data` compound.
    pub data: Compound,
}

/// Where new players appear.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spawn {
    pub pos: [i32; 3],
    pub yaw: f32,
    pub pitch: f32,
}

impl LevelData {
    /// A fresh overworld. `version` is the release name and `data_version`
    /// its world version, both from the data generator.
    pub fn new(name: &str, version: &str, data_version: i32, spawn: Spawn) -> Self {
        let version_info = Compound::new()
            .with("Id", data_version)
            .with("Name", version)
            .with("Series", "main")
            .with("Snapshot", false);
        let mut level = Self {
            data: Compound::new()
                .with("DataVersion", data_version)
                .with("version", ANVIL_VERSION)
                .with("Version", version_info)
                .with("LevelName", name)
                .with("initialized", true)
                .with("Time", 0i64),
        };
        level.set_spawn(spawn);
        level
    }

    /// Reads `level.dat` from a world folder, falling back to `level.dat_old`
    /// as vanilla does. `None` if neither exists.
    pub fn read(world: &Path) -> Result<Option<Self>> {
        let mut first_error = None;
        for name in ["level.dat", "level.dat_old"] {
            match Self::read_file(&world.join(name)) {
                Ok(Some(level)) => return Ok(Some(level)),
                Ok(None) => {}
                Err(e) => {
                    warn!("can't read {name}: {e}");
                    first_error.get_or_insert(e);
                }
            }
        }
        first_error.map_or(Ok(None), Err)
    }

    fn read_file(path: &Path) -> Result<Option<Self>> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        // Vanilla's quota for level.dat: 100 MiB of accounted heap.
        let (_, root) =
            patinamc_nbt::read_disk_gzip(std::io::BufReader::new(file), Limits::level_data())?;
        let data = root
            .into_compound()
            .and_then(|mut root| root.remove("Data"))
            .and_then(Tag::into_compound)
            .ok_or_else(|| Error::corrupt(format!("{} has no Data compound", path.display())))?;
        Ok(Some(Self { data }))
    }

    /// Writes `level.dat` without ever leaving the folder without one: the
    /// new file is synced under a temporary name, the previous one is kept as
    /// `level.dat_old`, then the new one is renamed over it.
    pub fn write(&self, world: &Path) -> Result<()> {
        fs::create_dir_all(world)?;
        let temp = world.join("level.dat.tmp");
        let root = Compound::new().with("Data", self.data.clone());
        let mut file = File::create(&temp)?;
        patinamc_nbt::write_disk_gzip(&mut file, "", &Tag::compound(root))?;
        file.flush()?;
        file.sync_all()?;
        let current = world.join("level.dat");
        if current.exists() {
            fs::copy(&current, world.join("level.dat_old"))?;
        }
        fs::rename(&temp, &current)?;
        File::open(world)?.sync_all()?;
        Ok(())
    }

    pub fn data_version(&self) -> Option<i32> {
        self.data.int("DataVersion")
    }

    pub fn spawn(&self) -> Option<Spawn> {
        let spawn = self.data.compound("spawn")?;
        let &[x, y, z] = spawn.int_array("pos")? else {
            return None;
        };
        Some(Spawn {
            pos: [x, y, z],
            yaw: spawn.float("yaw").unwrap_or(0.0),
            pitch: spawn.float("pitch").unwrap_or(0.0),
        })
    }

    pub fn set_spawn(&mut self, spawn: Spawn) {
        let compound = Compound::new()
            .with("pos", spawn.pos.to_vec())
            .with("yaw", spawn.yaw)
            .with("pitch", spawn.pitch)
            .with("dimension", "minecraft:overworld");
        self.data.insert("spawn", compound);
    }

    /// The game time in ticks.
    pub fn time(&self) -> i64 {
        self.data.long("Time").unwrap_or(0)
    }

    /// Records a save: game time, the wall clock, and this server's brand,
    /// which vanilla also notes for modded servers.
    pub fn mark_saved(&mut self, time: i64, brand: &str) {
        self.data.insert("Time", time);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64);
        self.data.insert("LastPlayed", now);
        let mut brands: Vec<Tag> = self
            .data
            .list("ServerBrands")
            .map(<[Tag]>::to_vec)
            .unwrap_or_default();
        if !brands.iter().any(|b| b.as_str() == Some(brand)) {
            brands.push(Tag::string(brand));
        }
        self.data.insert("ServerBrands", brands);
        self.data.insert("WasModded", true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_world_round_trips_through_disk() {
        let dir = std::env::temp_dir().join(format!("patinamc-level-{}", std::process::id()));
        let spawn = Spawn {
            pos: [8, 64, -8],
            yaw: 90.0,
            pitch: 0.0,
        };
        let mut level = LevelData::new("world", "26.3", 5023, spawn);
        level.mark_saved(1234, "patinamc");
        level.write(&dir).unwrap();
        level.mark_saved(1235, "patinamc");
        level.write(&dir).unwrap();

        let read = LevelData::read(&dir).unwrap().unwrap();
        assert_eq!(read.spawn(), Some(spawn));
        assert_eq!(read.time(), 1235);
        assert_eq!(read.data.list("ServerBrands").unwrap().len(), 1);
        // The previous save is kept as level.dat_old.
        let old = LevelData::read_file(&dir.join("level.dat_old"))
            .unwrap()
            .unwrap();
        assert_eq!(old.time(), 1234);
        fs::remove_dir_all(dir).unwrap();
    }
}
