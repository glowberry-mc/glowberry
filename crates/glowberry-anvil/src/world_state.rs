//! `data/minecraft/world_clocks.dat` and `data/minecraft/weather.dat`:
//! vanilla's persisted day/night clock and weather state.

use std::{
    fs::{self, File},
    io::{BufReader, ErrorKind, Write},
    path::{Path, PathBuf},
};

use glowberry_nbt::{Compound, Limits, Tag};

use crate::{Error, Result};

/// `data/minecraft/world_clocks.dat`.
#[derive(Clone, Debug, PartialEq)]
pub struct WorldClocks {
    pub data: Compound,
    pub data_version: i32,
}

impl WorldClocks {
    pub fn new(data_version: i32) -> Self {
        let data = Compound::new()
            .with(
                "minecraft:overworld",
                Compound::new().with("total_ticks", 0i64),
            )
            .with(
                "minecraft:the_end",
                Compound::new().with("total_ticks", 0i64),
            );
        Self { data, data_version }
    }

    fn path(world: &Path) -> PathBuf {
        world.join("data/minecraft/world_clocks.dat")
    }

    pub fn read(world: &Path) -> Result<Option<Self>> {
        read_saved_data(&Self::path(world))
            .map(|opt| opt.map(|(data, data_version)| Self { data, data_version }))
    }

    pub fn write(&self, world: &Path) -> Result<()> {
        write_saved_data(&Self::path(world), &self.data, self.data_version)
    }

    pub fn overworld_ticks(&self) -> i64 {
        self.ticks("minecraft:overworld")
    }

    pub fn end_ticks(&self) -> i64 {
        self.ticks("minecraft:the_end")
    }

    fn ticks(&self, clock: &str) -> i64 {
        self.data
            .compound(clock)
            .and_then(|c| c.long("total_ticks"))
            .unwrap_or(0)
    }

    pub fn set_overworld_ticks(&mut self, ticks: i64) {
        self.set_ticks("minecraft:overworld", ticks);
    }

    /// Both clocks run even when nobody is in their dimensions. The End's
    /// fixed sky comes from its dimension type, so it isn't tied to this clock.
    pub fn advance(&mut self) {
        for clock in ["minecraft:overworld", "minecraft:the_end"] {
            let next = self.ticks(clock).saturating_add(1);
            self.set_ticks(clock, next);
        }
    }

    fn set_ticks(&mut self, id: &str, ticks: i64) {
        if let Some(clock) = self.data.compound_mut(id) {
            if let Some(total) = clock.get_mut("total_ticks") {
                *total = Tag::Long(ticks);
            } else {
                clock.insert("total_ticks", ticks);
            }
        } else {
            self.data
                .insert(id, Compound::new().with("total_ticks", ticks));
        }
    }
}

/// `data/minecraft/weather.dat`.
#[derive(Clone, Debug, PartialEq)]
pub struct WeatherData {
    pub clear_weather_time: i32,
    pub rain_time: i32,
    pub raining: bool,
    pub thunder_time: i32,
    pub thundering: bool,
    pub data_version: i32,
}

impl WeatherData {
    pub fn new(data_version: i32) -> Self {
        Self {
            clear_weather_time: 0,
            rain_time: 12_000,
            raining: false,
            thunder_time: 12_000,
            thundering: false,
            data_version,
        }
    }

    fn path(world: &Path) -> PathBuf {
        world.join("data/minecraft/weather.dat")
    }

    pub fn read(world: &Path) -> Result<Option<Self>> {
        let Some((data, data_version)) = read_saved_data(&Self::path(world))? else {
            return Ok(None);
        };
        Ok(Some(Self::from_data(&data, data_version)))
    }

    pub fn from_data(data: &Compound, data_version: i32) -> Self {
        Self {
            clear_weather_time: data.int("clear_weather_time").unwrap_or(0),
            rain_time: data.int("rain_time").unwrap_or(12_000),
            raining: data.bool("raining").unwrap_or(false),
            thunder_time: data.int("thunder_time").unwrap_or(12_000),
            thundering: data.bool("thundering").unwrap_or(false),
            data_version,
        }
    }

    pub fn write(&self, world: &Path) -> Result<()> {
        write_saved_data(&Self::path(world), &self.to_data(), self.data_version)
    }

    pub fn to_data(&self) -> Compound {
        Compound::new()
            .with("clear_weather_time", self.clear_weather_time)
            .with("rain_time", self.rain_time)
            .with("raining", self.raining)
            .with("thunder_time", self.thunder_time)
            .with("thundering", self.thundering)
    }
}

/// Reads the data compound and its version from a level saved data file.
pub fn read_saved_data(path: &Path) -> Result<Option<(Compound, i32)>> {
    let file = match File::open(path) {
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
    Ok(Some((data, data_version)))
}

/// Writes a versioned level saved data file by atomic rename.
pub fn write_saved_data(path: &Path, data: &Compound, data_version: i32) -> Result<()> {
    let dir = path.parent().expect("path has parent");
    fs::create_dir_all(dir)?;
    let temp = path.with_extension("dat.tmp");
    let root = Compound::new()
        .with("data", data.clone())
        .with("DataVersion", data_version);
    let mut file = File::create(&temp)?;
    glowberry_nbt::write_disk_gzip(&mut file, "", &Tag::compound(root))?;
    file.flush()?;
    file.sync_all()?;
    fs::rename(&temp, path)?;
    File::open(dir)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advancing_keeps_clock_order_and_unknown_data() {
        let mut clocks = WorldClocks {
            data: Compound::new()
                .with(
                    "minecraft:the_end",
                    Compound::new()
                        .with("mod:before", "end")
                        .with("total_ticks", 72i64),
                )
                .with("mod:clock", Compound::new().with("total_ticks", 123i64))
                .with(
                    "minecraft:overworld",
                    Compound::new()
                        .with("total_ticks", 24i64)
                        .with("mod:after", "overworld"),
                ),
            data_version: 5023,
        };
        clocks.advance();
        assert_eq!(clocks.overworld_ticks(), 25);
        assert_eq!(clocks.end_ticks(), 73);
        assert_eq!(clocks.ticks("mod:clock"), 123);
        let keys = |compound: &Compound| {
            compound
                .iter()
                .map(|(key, _)| key.to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            keys(&clocks.data),
            ["minecraft:the_end", "mod:clock", "minecraft:overworld"]
        );
        let end = clocks.data.compound("minecraft:the_end").unwrap();
        assert_eq!(keys(end), ["mod:before", "total_ticks"]);
        assert_eq!(end.str("mod:before"), Some("end"));
        let overworld = clocks.data.compound("minecraft:overworld").unwrap();
        assert_eq!(keys(overworld), ["total_ticks", "mod:after"]);
        assert_eq!(overworld.str("mod:after"), Some("overworld"));
    }

    #[test]
    fn clocks_and_weather_round_trip() {
        let dir =
            std::env::temp_dir().join(format!("glowberry-world-state-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        let mut clocks = WorldClocks::new(5023);
        clocks.set_overworld_ticks(6000);
        clocks.write(&dir).unwrap();
        let read_clocks = WorldClocks::read(&dir).unwrap().unwrap();
        assert_eq!(read_clocks.overworld_ticks(), 6000);

        let weather = WeatherData {
            clear_weather_time: 0,
            rain_time: 4000,
            raining: true,
            thunder_time: 2000,
            thundering: true,
            data_version: 5023,
        };
        weather.write(&dir).unwrap();
        let read_weather = WeatherData::read(&dir).unwrap().unwrap();
        assert_eq!(read_weather, weather);

        fs::remove_dir_all(dir).unwrap();
    }
}
