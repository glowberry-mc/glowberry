//! `data/minecraft/world_gen_settings.dat`: the world seed and each
//! dimension's generator.
//!
//! Vanilla reads this file to generate chunks the world doesn't have yet, so
//! a world Glowberry creates writes the same settings vanilla would. Unknown
//! keys are kept, so a vanilla world's file is written back unchanged.

use std::{
    fs::{self, File},
    io::{BufReader, ErrorKind, Write},
    path::{Path, PathBuf},
};

use glowberry_nbt::{Compound, Limits, Tag};

use crate::{Error, Result};

#[derive(Clone, Debug, PartialEq)]
pub struct WorldGenSettings {
    /// The `data` compound.
    pub data: Compound,
    /// The world version the file was written by.
    pub data_version: i32,
}

/// A `noise` generator with one of vanilla's biome presets and one of its
/// noise settings, as vanilla's world presets build them.
pub fn noise_generator(settings: &str, biomes: &str) -> Compound {
    let biome_source = Compound::new()
        .with("preset", biomes)
        .with("type", "minecraft:multi_noise");
    with_biome_source(settings, biome_source)
}

/// As [`noise_generator`], with `biome` everywhere.
pub fn single_biome_generator(settings: &str, biome: &str) -> Compound {
    let biome_source = Compound::new()
        .with("type", "minecraft:fixed")
        .with("biome", biome);
    with_biome_source(settings, biome_source)
}

fn with_biome_source(settings: &str, biome_source: Compound) -> Compound {
    Compound::new()
        .with("settings", settings)
        .with("biome_source", biome_source)
        .with("type", "minecraft:noise")
}

fn dimension(kind: &str, generator: Compound) -> Compound {
    Compound::new()
        .with("generator", generator)
        .with("type", kind)
}

impl WorldGenSettings {
    /// Settings for a new world, with `overworld` as the overworld's
    /// `generator` compound and vanilla's nether and end.
    pub fn new(seed: i64, overworld: Compound, data_version: i32) -> Self {
        let end = Compound::new()
            .with("settings", "minecraft:end")
            .with(
                "biome_source",
                Compound::new().with("type", "minecraft:the_end"),
            )
            .with("type", "minecraft:noise");
        let dimensions = Compound::new()
            .with(
                "minecraft:overworld",
                dimension("minecraft:overworld", overworld),
            )
            .with(
                "minecraft:the_nether",
                dimension(
                    "minecraft:the_nether",
                    noise_generator("minecraft:nether", "minecraft:nether"),
                ),
            )
            .with("minecraft:the_end", dimension("minecraft:the_end", end));
        Self {
            // Vanilla's `generate-structures` and bonus chest defaults.
            data: Compound::new()
                .with("bonus_chest", false)
                .with("seed", seed)
                .with("generate_structures", true)
                .with("dimensions", dimensions),
            data_version,
        }
    }

    /// The overworld generator of vanilla's `normal` world type.
    pub fn normal_overworld() -> Compound {
        noise_generator("minecraft:overworld", "minecraft:overworld")
    }

    fn path(world: &Path) -> PathBuf {
        world.join("data/minecraft/world_gen_settings.dat")
    }

    /// Reads the file from a world folder. `None` if there is none.
    pub fn read(world: &Path) -> Result<Option<Self>> {
        let path = Self::path(world);
        let file = match File::open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        let (_, root) = glowberry_nbt::read_disk_gzip(BufReader::new(file), Limits::level_data())?;
        let mut root = root
            .into_compound()
            .ok_or_else(|| Error::corrupt(format!("{} is not a compound", path.display())))?;
        let data_version = root.int("DataVersion").unwrap_or(0);
        let data = root
            .remove("data")
            .and_then(Tag::into_compound)
            .ok_or_else(|| Error::corrupt(format!("{} has no data compound", path.display())))?;
        Ok(Some(Self { data, data_version }))
    }

    /// Writes the file, replacing any previous one only once the new one is
    /// on disk.
    pub fn write(&self, world: &Path) -> Result<()> {
        let path = Self::path(world);
        let dir = path.parent().expect("the path has a parent");
        fs::create_dir_all(dir)?;
        let temp = path.with_extension("dat.tmp");
        let root = Compound::new()
            .with("data", self.data.clone())
            .with("DataVersion", self.data_version);
        let mut file = File::create(&temp)?;
        glowberry_nbt::write_disk_gzip(&mut file, "", &Tag::compound(root))?;
        file.flush()?;
        file.sync_all()?;
        fs::rename(&temp, &path)?;
        File::open(dir)?.sync_all()?;
        Ok(())
    }

    pub fn seed(&self) -> Option<i64> {
        self.data.long("seed")
    }

    /// Whether new chunks get structures, vanilla's `generate-structures`.
    pub fn generates_structures(&self) -> bool {
        self.data.bool("generate_structures").unwrap_or(true)
    }

    pub fn with_structures(mut self, on: bool) -> Self {
        self.data.insert("generate_structures", on);
        self
    }

    /// A dimension's whole entry: its `type` and its `generator`.
    pub fn dimension(&self, id: &str) -> Option<&Compound> {
        self.data.compound("dimensions")?.compound(id)
    }

    /// Gives a dimension of vanilla's another generator.
    pub fn set_generator(&mut self, id: &str, generator: Compound) {
        let dimensions = self.data.compound_mut("dimensions");
        if let Some(dimension) = dimensions.and_then(|all| all.compound_mut(id)) {
            dimension.insert("generator", generator);
        }
    }

    /// The overworld's `generator` compound.
    pub fn overworld(&self) -> Option<&Compound> {
        self.dimension("minecraft:overworld")?.compound("generator")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The keys and values vanilla 26.3 writes for a new `normal` world.
    #[test]
    fn normal_world_matches_vanilla() {
        let settings = WorldGenSettings::new(-42, WorldGenSettings::normal_overworld(), 5023);
        let data = &settings.data;
        assert_eq!(data.long("seed"), Some(-42));
        assert_eq!(data.bool("generate_structures"), Some(true));
        assert_eq!(data.bool("bonus_chest"), Some(false));
        let generator = |dimension: &str| {
            data.compound("dimensions")
                .and_then(|d| d.compound(dimension))
                .and_then(|d| d.compound("generator"))
                .unwrap()
        };
        let overworld = generator("minecraft:overworld");
        assert_eq!(overworld.str("type"), Some("minecraft:noise"));
        assert_eq!(overworld.str("settings"), Some("minecraft:overworld"));
        let biomes = overworld.compound("biome_source").unwrap();
        assert_eq!(biomes.str("type"), Some("minecraft:multi_noise"));
        assert_eq!(biomes.str("preset"), Some("minecraft:overworld"));
        assert_eq!(
            generator("minecraft:the_nether").str("settings"),
            Some("minecraft:nether")
        );
        let end = generator("minecraft:the_end");
        assert_eq!(end.str("settings"), Some("minecraft:end"));
        assert_eq!(
            end.compound("biome_source").unwrap().str("type"),
            Some("minecraft:the_end")
        );
    }

    #[test]
    fn round_trips_through_disk() {
        let dir =
            std::env::temp_dir().join(format!("glowberry-gen-settings-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(WorldGenSettings::read(&dir).unwrap(), None);
        let settings = WorldGenSettings::new(7, WorldGenSettings::normal_overworld(), 5023);
        settings.write(&dir).unwrap();
        let read = WorldGenSettings::read(&dir).unwrap().unwrap();
        assert_eq!(read, settings);
        assert_eq!(read.seed(), Some(7));
        assert!(read.generates_structures());
        assert_eq!(
            read.overworld().and_then(|g| g.str("type")),
            Some("minecraft:noise")
        );
        // Vanilla's `generate-structures=false` survives the round trip.
        read.with_structures(false).write(&dir).unwrap();
        let read = WorldGenSettings::read(&dir).unwrap().unwrap();
        assert!(!read.generates_structures());
        fs::remove_dir_all(dir).unwrap();
    }
}
